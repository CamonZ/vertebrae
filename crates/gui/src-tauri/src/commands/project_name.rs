use super::*;
use vertebrae_sacrum_client::VertebraeConfigFile;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProjectNameCheck {
    Available { slug: String },
    AlreadyAdded { slug: String },
    Taken { slug: String, path: String },
    Unusable,
}

impl ProjectNameCheck {
    pub(crate) fn into_slug(self, name: &str) -> Result<String, CommandError> {
        let message = match self {
            Self::Available { slug } | Self::AlreadyAdded { slug } => return Ok(slug),
            Self::Taken { slug, path } => {
                format!("Project '{slug}' already exists at {path}. Choose another name.")
            }
            Self::Unusable => format!("Could not create valid slug from: {name}"),
        };

        Err(CommandError { message })
    }
}

#[tauri::command]
#[specta::specta]
pub async fn check_project_name(
    path: String,
    name: String,
) -> Result<ProjectNameCheck, CommandError> {
    let project_root = canonical_project_root(&path)?;
    let config = vertebrae_sacrum_client::load_config_file().map_err(|error| CommandError {
        message: format!("Failed to load config file: {error}"),
    })?;

    Ok(check_name(&config, &name, &project_root))
}

pub(crate) fn check_name(
    config: &VertebraeConfigFile,
    name: &str,
    project_root: &Path,
) -> ProjectNameCheck {
    let slug = slug::slugify(name);
    let registered = config.projects.get(&slug);

    if registered.is_some_and(|project| is_same_directory(&project.path, project_root)) {
        return ProjectNameCheck::AlreadyAdded { slug };
    }

    let added_as = config
        .projects
        .iter()
        .find(|(_, project)| is_same_directory(&project.path, project_root));

    if let Some((existing_slug, _)) = added_as {
        return ProjectNameCheck::AlreadyAdded {
            slug: existing_slug.clone(),
        };
    }

    match registered {
        _ if slug.is_empty() => ProjectNameCheck::Unusable,
        Some(project) => ProjectNameCheck::Taken {
            slug,
            path: project.path.clone(),
        },
        None => ProjectNameCheck::Available { slug },
    }
}

fn is_same_directory(configured_path: &str, project_root: &Path) -> bool {
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());

    canonical(Path::new(configured_path)) == canonical(project_root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators as gs;
    use std::collections::BTreeMap;

    const NAMES: [(&str, &str); 8] = [
        ("alpha", "alpha"),
        ("Alpha", "alpha"),
        ("  alpha!  ", "alpha"),
        ("alpha 2", "alpha-2"),
        ("Ünïcode", "unicode"),
        ("unicode", "unicode"),
        ("!!!", ""),
        ("   ", ""),
    ];

    fn register(config: &mut VertebraeConfigFile, slug: &str, path: &Path) {
        config.projects.insert(
            slug.to_string(),
            vertebrae_sacrum_client::ProjectSection {
                id: format!("{slug}-id"),
                path: path.to_string_lossy().into_owned(),
            },
        );
    }

    fn expected(
        added: &BTreeMap<String, PathBuf>,
        requested: &str,
        folder: &Path,
    ) -> ProjectNameCheck {
        if let Some((slug, _)) = added.iter().find(|(_, path)| path.as_path() == folder) {
            return ProjectNameCheck::AlreadyAdded { slug: slug.clone() };
        }

        match (requested, added.get(requested)) {
            ("", _) => ProjectNameCheck::Unusable,
            (slug, Some(path)) => ProjectNameCheck::Taken {
                slug: slug.to_string(),
                path: path.to_string_lossy().into_owned(),
            },
            (slug, None) => ProjectNameCheck::Available {
                slug: slug.to_string(),
            },
        }
    }

    #[hegel::test(test_cases = 100)]
    fn adding_folders_matches_a_registry_with_one_entry_per_folder_and_slug(tc: hegel::TestCase) {
        let root = tempfile::tempdir().unwrap();
        let folders: Vec<PathBuf> = (0..4)
            .map(|index| root.path().join(format!("folder-{index}")))
            .collect();
        folders
            .iter()
            .for_each(|folder| std::fs::create_dir(folder).unwrap());

        let mut config = VertebraeConfigFile::default();
        let mut added = BTreeMap::<String, PathBuf>::new();

        for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(12)) {
            let folder = &folders[tc.draw(gs::integers::<usize>().max_value(folders.len() - 1))];
            let (name, slug) = tc.draw(gs::sampled_from(NAMES.to_vec()));
            let indirect = folder.join("..").join(folder.file_name().unwrap());

            let check = check_name(&config, name, &indirect);
            assert_eq!(check, expected(&added, slug, folder));

            match check.clone().into_slug(name) {
                Ok(slug) => {
                    register(&mut config, &slug, folder);
                    added.insert(slug.clone(), folder.clone());
                    assert_eq!(
                        check_name(&config, name, folder),
                        ProjectNameCheck::AlreadyAdded { slug }
                    );
                }
                Err(error) => assert!(
                    error.message.contains(name) || error.message.contains(slug),
                    "{}",
                    error.message
                ),
            }

            let distinct: std::collections::BTreeSet<_> = added.values().collect();
            assert_eq!(distinct.len(), added.len());
            assert_eq!(config.projects.len(), added.len());
        }
    }

    #[test]
    fn a_folder_saved_twice_keeps_the_entry_that_matches_the_name() {
        let folder = tempfile::tempdir().unwrap();
        let mut config = VertebraeConfigFile::default();
        register(&mut config, "alpha", folder.path());
        register(&mut config, "beta", folder.path());

        assert_eq!(
            check_name(&config, "Beta", folder.path()),
            ProjectNameCheck::AlreadyAdded {
                slug: "beta".to_string()
            }
        );
    }
}
