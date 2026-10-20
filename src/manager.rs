use std::{fs::symlink_metadata, io::ErrorKind, os::unix::fs::symlink, path::PathBuf};

pub struct Manager {
    table: toml::Table,
    src_dir: PathBuf,
    dst_dir: PathBuf,
    dry_run: bool,
}

impl Manager {
    pub fn new(text: &str, dry_run: bool) -> std::io::Result<Manager> {
        Manager::parse(text, dry_run, true)
    }

    /// .deployed dirs were canonicalized when written, don't do it again
    /// so src_dir doesn't cause a crash after it has been moved or deleted
    pub fn from_deployed(text: &str, dry_run: bool) -> std::io::Result<Manager> {
        let manager = Manager::parse(text, dry_run, false)?;

        // Older versions wrote the config name unquoted
        for (config, value) in manager.table.iter() {
            if let Some(table) = value.as_table() {
                if !table.is_empty() && table.values().all(|value| value.is_table()) {
                    println!(
                        ".deployed file is from an older version, \
                         remove the links of config \"{config}.*\" by hand"
                    );
                }
            }
        }

        Ok(manager)
    }

    fn parse(text: &str, dry_run: bool, canonicalize_dirs: bool) -> std::io::Result<Manager> {
        let serialized: toml::Table = match toml::from_str(text) {
            Ok(serialized) => serialized,
            Err(error) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    error.to_string(),
                ));
            }
        };

        let src_dir = parse_dir(&serialized, "src_dir", canonicalize_dirs)?;
        let dst_dir = parse_dir(&serialized, "dst_dir", canonicalize_dirs)?;

        Ok(Manager {
            table: serialized,
            src_dir,
            dst_dir,
            dry_run,
        })
    }

    pub fn entries(&self) -> Vec<String> {
        let mut entries: Vec<String> = std::vec![];
        for (configuration, value) in self.table.iter() {
            if value.is_table() {
                entries.push(format!("{}", configuration.to_string()));
            }
        }

        return entries;
    }

    pub fn print_full_config(&self) {
        for config in self.entries() {
            println!("Config {}:", config);

            let links = match self.links(config.as_str()) {
                Ok(links) => links,
                Err(error) => {
                    println!("{error}");
                    return;
                }
            };

            for (src, dst) in links {
                println!("  symlink src: {} -> dst: {}", src, dst);
            }
        }
    }

    pub fn serialize_config_to_string(&self, config: &str) -> std::io::Result<String> {
        let table = match self.table.get(config).and_then(|value| value.as_table()) {
            Some(table) => table,
            None => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("config \"{config}\" not found"),
                ));
            }
        };

        let src_dir = self.src_dir.to_str().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "src_dir not a real path")
        })?;

        let dst_dir = self.dst_dir.to_str().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "dst_dir not a real path")
        })?;

        // Built as a table rather than formatted by hand so config names and paths get quoted
        let mut deployed = toml::Table::new();
        deployed.insert(String::from("src_dir"), toml::Value::from(src_dir));
        deployed.insert(String::from("dst_dir"), toml::Value::from(dst_dir));
        deployed.insert(String::from(config), toml::Value::Table(table.clone()));

        match toml::ser::to_string(&deployed) {
            Ok(deployed) => Ok(deployed),
            Err(error) => Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                error.to_string(),
            )),
        }
    }

    pub fn deploy_config(&self, config: &str) {
        if self.dry_run {
            println!("Deploying config: \"{config}\"");
        }

        let links = match self.links(config) {
            Ok(links) => links,
            Err(error) => {
                println!("{error}");
                return;
            }
        };

        for (src, dst) in links {
            match symlink_or_replace(src.as_str(), dst.as_str(), self.dry_run) {
                Ok(()) => (),
                Err(error) => {
                    println!("Error: {}", error.to_string());
                    println!("failed original: {}, to link {}", src, dst);
                }
            };
        }
    }

    pub fn clean_config(&self, config: &str) {
        if self.dry_run {
            println!("Cleaning config: \"{config}\"");
        }

        let links = match self.links(config) {
            Ok(links) => links,
            Err(error) => {
                println!("{error}");
                return;
            }
        };

        for (_src, dst) in links {
            if std::path::Path::new(&dst).is_symlink() {
                match remove_symlink(dst.as_str(), self.dry_run) {
                    Ok(()) => (),
                    Err(error) => {
                        println!("Error: {}", error.to_string());
                        println!("failed to remove link {}", dst);
                    }
                }
            }
        }
    }

    fn links(&self, config: &str) -> std::io::Result<Vec<(String, String)>> {
        let mut paths = Vec::new();

        let table = if let Some(table) = self.table.get(config).and_then(|value| value.as_table()) {
            table
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("config \"{config}\" does not exist"),
            ));
        };

        for (dst_org, src_org) in table {
            let dst: String = match self.full_path(dst_org, false) {
                Ok(dst) => dst,
                Err(error) => {
                    println!(
                        "Failed to get full path of {}, error: {}",
                        dst_org,
                        error.to_string()
                    );
                    continue;
                }
            };

            let src: String;
            if let Some(src_org) = src_org.as_str() {
                src = match self.full_path(src_org, true) {
                    Ok(src) => src,
                    Err(error) => {
                        println!(
                            "Failed to get full path of {}, error: {}",
                            src_org,
                            error.to_string()
                        );
                        continue;
                    }
                };
            } else {
                println!("Error: src not a string");
                continue;
            }

            paths.push((src, dst));
        }

        Ok(paths)
    }

    fn full_path(&self, dir: &str, is_src: bool) -> std::io::Result<String> {
        let base = if is_src { &self.src_dir } else { &self.dst_dir };
        // join replaces base when the path is absolute, which includes an expanded ~
        let path = base.join(expand_tilde(std::path::Path::new(dir))?);

        Ok(path.display().to_string())
    }
} // impl Manager

fn symlink_or_replace(src: &str, dst: &str, dry_run: bool) -> std::io::Result<()> {
    if dry_run {
        println!("symlink src: \"{src}\" -> dst: \"{dst}\"");
        Ok(())
    } else {
        let parent_path = match std::path::Path::new(dst).parent() {
            Some(parent) => parent,
            None => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "parent does not exist",
                ));
            }
        };

        if parent_path.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "parent is a file, not a directory",
            ));
        }

        if parent_path.is_dir() == false {
            std::fs::create_dir_all(parent_path)?;
        }

        if let Err(error) = symlink(src, dst) {
            if error.kind() == ErrorKind::AlreadyExists {
                if symlink_metadata(dst)?.is_symlink() {
                    std::fs::remove_file(dst)?;
                    symlink(src, dst)?;
                } else {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "not a symlink",
                    ));
                }
            } else {
                return Err(error);
            }
        }

        Ok(())
    }
}

fn remove_symlink(link: &str, dry_run: bool) -> std::io::Result<()> {
    if dry_run {
        println!("removing symlink: \"{link}\"");
    } else {
        let meta = symlink_metadata(link)?;
        if meta.is_symlink() {
            std::fs::remove_file(link)?;
        }
    }
    Ok(())
}

/// Replaces a leading ~ with $HOME, any other path is returned as-is
fn expand_tilde(path: &std::path::Path) -> std::io::Result<PathBuf> {
    match path.strip_prefix("~") {
        Ok(path) => match std::env::var("HOME") {
            Ok(home) => Ok(PathBuf::from(home).join(path)),
            Err(_error) => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "HOME environment variable does not exist",
            )),
        },
        Err(_error) => Ok(path.to_path_buf()),
    }
}

fn canonicalize(path: std::path::PathBuf) -> std::io::Result<PathBuf> {
    let path = expand_tilde(&path)?;

    Ok(match path.canonicalize() {
        Ok(path) => path,
        Err(error) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!(
                    "Failed to canonicalize path {} with error {}",
                    path.display(),
                    error
                ),
            ));
        }
    })
}

/// Reads `key` as a path, or an empty path when it is not set
fn parse_dir(table: &toml::Table, key: &str, canonicalize_dir: bool) -> std::io::Result<PathBuf> {
    let dir = match table.get(key).and_then(|v| v.as_str()) {
        Some(dir) => PathBuf::from(dir),
        None => return Ok(PathBuf::new()),
    };

    if canonicalize_dir {
        canonicalize(dir)
    } else {
        Ok(dir)
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::{canonicalize, Manager};

    #[test]
    fn test_canonicalize() {
        let path = std::path::PathBuf::from_str("~/.config").unwrap();
        let path = canonicalize(path).unwrap();

        let mut actual = std::env::var("HOME").unwrap();
        actual.push_str("/.config");
        assert_eq!(path.display().to_string(), actual);
    }

    #[test]
    fn test_canonicalize_2() {
        let path = std::path::PathBuf::from_str("tests/~").unwrap();
        let path = canonicalize(path).unwrap();

        let mut actual = std::env::var("PWD").unwrap();
        actual.push_str("/tests/~");
        assert_eq!(path.display().to_string(), actual);
    }

    #[test]
    fn test_full_path() {
        let manager =
            Manager::new("src_dir = \"tests/src\"\ndst_dir = \"tests/dst\"\n", true).unwrap();
        let home = std::env::var("HOME").unwrap();
        let expected = std::path::Path::new(&home).join("x").display().to_string();
        assert_eq!(manager.full_path("~/x", false).unwrap(), expected);
        assert_eq!(manager.full_path("/abs/x", true).unwrap(), "/abs/x");

        let src = manager.full_path("x", true).unwrap();
        let dst = manager.full_path("x", false).unwrap();
        assert!(src.ends_with("tests/src/x"));
        assert!(dst.ends_with("tests/dst/x"));
    }

    #[test]
    fn test_missing_keys() {
        let manager = Manager::new("title = \"t\"\n[config]\n1 = \"1\"\n", true).unwrap();

        manager.deploy_config("missing");
        manager.clean_config("missing");
        assert!(manager.serialize_config_to_string("missing").is_err());
        assert!(manager.serialize_config_to_string("title").is_err());
        // .deployed file written for a config without src_dir/dst_dir must load again
        let deployed = manager.serialize_config_to_string("config").unwrap();
        Manager::from_deployed(deployed.as_str(), true).unwrap();
    }
}
