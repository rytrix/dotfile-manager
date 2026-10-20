//! End-to-end tests that run the real binary against a scratch directory in
//! target/tmp, so nothing outside the build directory is touched.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    /// Fresh directory containing src/a, src/b and an empty dst/
    fn new(name: &str) -> Sandbox {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        fs::write(root.join("src/a"), "a").unwrap();
        fs::write(root.join("src/b"), "b").unwrap();
        Sandbox { root }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn is_link(&self, rel: &str) -> bool {
        self.path(rel).is_symlink()
    }

    /// Writes dots.toml with src_dir = <root>/src and dst_dir = <root>/dst
    fn write_config(&self, body: &str) {
        self.write_config_in("src", body);
    }

    fn write_config_in(&self, src: &str, body: &str) {
        let config = format!(
            "src_dir = '{}'\ndst_dir = '{}'\n{}",
            self.path(src).display(),
            self.path("dst").display(),
            body
        );
        fs::write(self.path("dots.toml"), config).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        // run inside the sandbox so a relative src_dir or dst_dir resolves there
        Command::new(env!("CARGO_BIN_EXE_dotfile-manager"))
            .current_dir(&self.root)
            .arg("-f")
            .arg(self.path("dots.toml"))
            .args(args)
            .output()
            .unwrap()
    }
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "dotfile-manager failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn deploy_replaces_existing_symlink() {
    let sb = Sandbox::new("deploy_replaces_existing_symlink");
    sb.write_config("[c]\na = 'a'\n");
    symlink(sb.path("src/b"), sb.path("dst/a")).unwrap();

    assert_success(&sb.run(&["-d", "c"]));
    assert_eq!(fs::read_to_string(sb.path("dst/a")).unwrap(), "a");
}

#[test]
fn deploy_creates_missing_parent_dirs() {
    let sb = Sandbox::new("deploy_creates_missing_parent_dirs");
    sb.write_config("[c]\n'nested/dir/a' = 'a'\n");

    assert_success(&sb.run(&["-d", "c"]));
    assert!(sb.is_link("dst/nested/dir/a"));
}

#[test]
fn deploy_does_not_replace_real_files() {
    let sb = Sandbox::new("deploy_does_not_replace_real_files");
    sb.write_config("[c]\na = 'a'\n");
    fs::write(sb.path("dst/a"), "mine").unwrap();

    let output = sb.run(&["-d", "c"]);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("not a symlink"),
        "real file at the destination was not reported"
    );
    assert_eq!(fs::read_to_string(sb.path("dst/a")).unwrap(), "mine");
}

#[test]
fn deploy_fails_when_parent_is_a_file() {
    let sb = Sandbox::new("deploy_fails_when_parent_is_a_file");
    sb.write_config("[c]\n'file/a' = 'a'\n");
    fs::write(sb.path("dst/file"), "mine").unwrap();

    let output = sb.run(&["-d", "c"]);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("parent is a file"),
        "parent that is a file was not reported"
    );
    assert_eq!(fs::read_to_string(sb.path("dst/file")).unwrap(), "mine");
}

// only a "~" path component means $HOME, so "~src" is a directory relative to the cwd
#[test]
fn tilde_prefixed_name_is_not_home() {
    let sb = Sandbox::new("tilde_prefixed_name_is_not_home");
    fs::rename(sb.path("src"), sb.path("~src")).unwrap();
    let config = format!(
        "src_dir = '~src'\ndst_dir = '{}'\n[c]\na = 'a'\n",
        sb.path("dst").display()
    );
    fs::write(sb.path("dots.toml"), config).unwrap();

    assert_success(&sb.run(&["-d", "c"]));
    assert_eq!(fs::read_to_string(sb.path("dst/a")).unwrap(), "a");
}

// src_dir is optional when every source is absolute, and the .deployed file it
// writes must load again on the next deploy
#[test]
fn missing_src_dir_does_not_panic() {
    let sb = Sandbox::new("missing_src_dir_does_not_panic");
    let config = format!(
        "dst_dir = '{}'\n[c]\na = '{}'\n",
        sb.path("dst").display(),
        sb.path("src/a").display()
    );
    fs::write(sb.path("dots.toml"), config).unwrap();

    assert_success(&sb.run(&["-d", "c"]));
    assert!(sb.is_link("dst/a"));
    assert_success(&sb.run(&["-d", "c"]));
}

#[test]
fn unknown_config_does_not_panic() {
    let sb = Sandbox::new("unknown_config_does_not_panic");
    sb.write_config("[c]\na = 'a'\n");

    let output = sb.run(&["--clean-config", "missing"]);
    assert!(
        !String::from_utf8_lossy(&output.stderr).contains("panicked"),
        "--clean-config with an unknown config panicked"
    );
}

#[test]
fn unknown_deploy_keeps_current_links() {
    let sb = Sandbox::new("unknown_deploy_keeps_current_links");
    sb.write_config("[good]\na = 'a'\nb = 'b'\n");
    assert_success(&sb.run(&["-d", "good"]));

    assert!(!sb.run(&["-d", "typo"]).status.success());
    assert!(
        sb.is_link("dst/a") && sb.is_link("dst/b"),
        "deploying an unknown config removed the current links"
    );
}

#[test]
fn deploying_non_table_key_fails_cleanly() {
    let sb = Sandbox::new("deploying_non_table_key_fails_cleanly");
    sb.write_config("[good]\na = 'a'\n");
    assert_success(&sb.run(&["-d", "good"]));

    assert!(
        !sb.run(&["-d", "src_dir"]).status.success(),
        "deploying a key that is not a config succeeded"
    );
    assert!(sb.is_link("dst/a"));

    // must not leave a .deployed file behind that breaks every later run
    assert_success(&sb.run(&["-d", "good"]));
    assert_success(&sb.run(&["-c"]));
}

// .deployed file left behind by older versions after deploying a non-table key
#[test]
fn empty_deployed_file_is_ignored() {
    let sb = Sandbox::new("empty_deployed_file_is_ignored");
    sb.write_config("[good]\na = 'a'\n");
    fs::write(
        sb.path("dots.toml.deployed"),
        "#Do not edit\n#Generated by \"dm\"\n",
    )
    .unwrap();

    assert_success(&sb.run(&["-d", "good"]));
    assert!(sb.is_link("dst/a"));
}

#[test]
fn symlink_errors_are_reported() {
    let sb = Sandbox::new("symlink_errors_are_reported");
    // longer than NAME_MAX, so symlink() fails with something other than AlreadyExists
    let long = "a".repeat(300);
    sb.write_config(&format!("[c]\n{long} = 'a'\n"));

    let output = sb.run(&["-d", "c"]);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("failed original"),
        "failed symlink was not reported"
    );
}

#[test]
fn clean_removes_dangling_links() {
    let sb = Sandbox::new("clean_removes_dangling_links");
    sb.write_config("[c]\na = 'a'\n");
    assert_success(&sb.run(&["-d", "c"]));

    fs::remove_file(sb.path("src/a")).unwrap();
    assert_success(&sb.run(&["-c"]));
    assert!(!sb.is_link("dst/a"), "clean left a dangling link behind");
}

// cleaning the old deployment only needs the dst paths, so a src_dir that no
// longer exists must not block the next deploy
#[test]
fn redeploy_after_moving_dotfiles() {
    let sb = Sandbox::new("redeploy_after_moving_dotfiles");
    sb.write_config("[c]\na = 'a'\n");
    assert_success(&sb.run(&["-d", "c"]));

    fs::rename(sb.path("src"), sb.path("moved")).unwrap();
    sb.write_config_in("moved", "[c]\na = 'a'\n");
    assert_success(&sb.run(&["-d", "c"]));
    assert!(
        sb.path("dst/a").exists(),
        "link does not point at the moved file"
    );
}

#[test]
fn config_name_with_space_redeploys() {
    let sb = Sandbox::new("config_name_with_space_redeploys");
    sb.write_config("[\"my laptop\"]\na = 'a'\n");

    assert_success(&sb.run(&["-d", "my laptop"]));
    assert_success(&sb.run(&["-d", "my laptop"]));
}

// "my.laptop" was written back as [my.laptop], a "laptop" table inside "my"
#[test]
fn config_name_with_dot_cleans_its_own_links() {
    let sb = Sandbox::new("config_name_with_dot_cleans_its_own_links");
    sb.write_config("[\"my.laptop\"]\na = 'a'\n");
    // a link the user made that is not part of any config
    symlink(sb.path("src/b"), sb.path("dst/laptop")).unwrap();

    assert_success(&sb.run(&["-d", "my.laptop"]));
    assert_success(&sb.run(&["-c"]));
    assert!(
        sb.is_link("dst/laptop"),
        "clean removed a link it never created"
    );
    assert!(!sb.is_link("dst/a"), "clean left the deployed link behind");
}

// Older versions wrote the config name unquoted, so a .deployed file for "my.laptop" has a
// [my.laptop] header, which reads back as a "laptop" table inside "my"
#[test]
fn old_deployed_file_with_dot_keeps_unrelated_links() {
    let sb = Sandbox::new("old_deployed_file_with_dot_keeps_unrelated_links");
    sb.write_config("[\"my.laptop\"]\na = 'a'\n");
    let deployed = format!(
        "src_dir = \"{}\"\ndst_dir = \"{}\"\n[my.laptop]\na = \"a\"\n",
        sb.path("src").display(),
        sb.path("dst").display()
    );
    fs::write(sb.path("dots.toml.deployed"), deployed).unwrap();
    // a link the user made that is not part of any config
    symlink(sb.path("src/b"), sb.path("dst/laptop")).unwrap();

    let output = sb.run(&["-c"]);
    assert_success(&output);
    assert!(
        sb.is_link("dst/laptop"),
        "clean removed a link it never created"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("older version"),
        "no warning about the links left behind"
    );
}

#[test]
fn quote_in_src_dir_redeploys() {
    let sb = Sandbox::new("quote_in_src_dir_redeploys");
    fs::rename(sb.path("src"), sb.path("src\"q")).unwrap();
    sb.write_config_in("src\"q", "[c]\na = 'a'\n");

    assert_success(&sb.run(&["-d", "c"]));
    assert_success(&sb.run(&["-d", "c"]));
}

#[test]
fn non_string_value_does_not_stop_deploy() {
    let sb = Sandbox::new("non_string_value_does_not_stop_deploy");
    sb.write_config("[c]\na = 'a'\nx = 1\nz = 'b'\n");

    sb.run(&["-d", "c"]);
    assert!(
        sb.is_link("dst/z"),
        "entries after a non-string value were skipped"
    );
}
