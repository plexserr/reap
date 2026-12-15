//! Corroborated signature rules (spec section 6).
//!
//! A directory is a candidate only if a rule's *basename* matches **and** its
//! corroboration holds (marker file inside, manifest beside it, or git-ignored
//! status). Basename-only matching is never enough: `build`, `dist`, `target`
//! and `env` are common names for source directories.
//!
//! Several rules can share a basename (`build`, `target`), so the index maps
//! each basename to an ordered list of rules and evaluates all of them.

use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Safe,
    Review,
    Danger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    PythonEnv,
    NodeModules,
    RustTarget,
    BuildArtifact,
    ToolCache,
    /// Holds results (for example `mlruns`); never regenerable, never pre-selected.
    ProjectData,
    DuplicateFile,
}

impl Category {
    /// Regenerable, project-scoped categories: the ones `--older-than` applies to.
    pub fn is_regenerable_project_item(self) -> bool {
        matches!(
            self,
            Category::PythonEnv
                | Category::NodeModules
                | Category::RustTarget
                | Category::BuildArtifact
        )
    }
}

/// One corroboration condition.
#[derive(Debug, Clone, Copy)]
pub enum Cond {
    /// A file or directory with this exact name next to the candidate.
    Sibling(&'static str),
    /// Any entry next to the candidate whose name starts with this prefix.
    SiblingPrefix(&'static str),
    /// A file or directory with this exact name inside the candidate.
    Inside(&'static str),
    /// The candidate directly contains a file with this extension.
    ContainsExt(&'static str),
    /// The path must be git-ignored (resolved later by one batched git query).
    GitIgnored,
}

#[derive(Debug)]
pub struct Rule {
    pub id: &'static str,
    pub name: &'static str,
    pub basenames: &'static [&'static str],
    /// Every condition must hold.
    pub all: &'static [Cond],
    /// If non-empty, at least one condition must hold.
    pub any: &'static [Cond],
    pub category: Category,
    pub risk: Risk,
    pub regen_hint: &'static str,
    /// Lower is evaluated first and wins the label on ambiguous matches.
    pub priority: u8,
}

pub static BUILTIN_RULES: &[Rule] = &[
    Rule {
        id: "python-venv",
        name: "Python virtual environment",
        basenames: &[".venv", "venv", "env", ".conda"],
        all: &[],
        any: &[Cond::Inside("pyvenv.cfg"), Cond::Inside("conda-meta")],
        category: Category::PythonEnv,
        risk: Risk::Safe,
        regen_hint: "pip install -r requirements.txt (~2 min)",
        priority: 10,
    },
    Rule {
        id: "node-modules",
        name: "Node.js dependencies",
        basenames: &["node_modules"],
        all: &[Cond::Sibling("package.json")],
        any: &[],
        category: Category::NodeModules,
        risk: Risk::Safe,
        regen_hint: "npm ci (~1 min)",
        priority: 10,
    },
    Rule {
        id: "next-build",
        name: "Next.js build output",
        basenames: &[".next"],
        all: &[Cond::Sibling("package.json")],
        any: &[Cond::SiblingPrefix("next.config.")],
        category: Category::BuildArtifact,
        risk: Risk::Safe,
        regen_hint: "next build",
        priority: 10,
    },
    Rule {
        id: "nuxt-build",
        name: "Nuxt build output",
        basenames: &[".nuxt"],
        all: &[Cond::Sibling("package.json")],
        any: &[Cond::SiblingPrefix("nuxt.config.")],
        category: Category::BuildArtifact,
        risk: Risk::Safe,
        regen_hint: "nuxt build",
        priority: 10,
    },
    Rule {
        id: "rust-target",
        name: "Rust build directory",
        basenames: &["target"],
        all: &[Cond::Sibling("Cargo.toml")],
        any: &[],
        category: Category::RustTarget,
        risk: Risk::Safe,
        regen_hint: "cargo build (minutes)",
        priority: 10,
    },
    Rule {
        id: "maven-target",
        name: "Maven build directory",
        basenames: &["target"],
        all: &[Cond::Sibling("pom.xml")],
        any: &[],
        category: Category::BuildArtifact,
        risk: Risk::Safe,
        regen_hint: "mvn package",
        priority: 20,
    },
    Rule {
        id: "cmake-build",
        name: "CMake build directory",
        basenames: &["build", "CMakeFiles"],
        all: &[],
        any: &[
            Cond::Sibling("CMakeLists.txt"),
            Cond::Sibling("CMakeCache.txt"),
            Cond::Inside("CMakeCache.txt"),
        ],
        category: Category::BuildArtifact,
        risk: Risk::Safe,
        regen_hint: "re-run cmake and build",
        priority: 20,
    },
    Rule {
        id: "gradle-build",
        name: "Gradle build directory",
        basenames: &["build"],
        all: &[],
        any: &[
            Cond::Sibling("build.gradle"),
            Cond::Sibling("build.gradle.kts"),
        ],
        category: Category::BuildArtifact,
        risk: Risk::Safe,
        regen_hint: "gradle build",
        priority: 20,
    },
    Rule {
        id: "gradle-cache",
        name: "Gradle project cache",
        basenames: &[".gradle"],
        all: &[],
        any: &[
            Cond::Sibling("build.gradle"),
            Cond::Sibling("build.gradle.kts"),
            Cond::Sibling("settings.gradle"),
            Cond::Sibling("settings.gradle.kts"),
        ],
        category: Category::BuildArtifact,
        risk: Risk::Safe,
        regen_hint: "regenerated on next gradle run",
        priority: 20,
    },
    Rule {
        id: "python-bytecode",
        name: "Python bytecode cache",
        basenames: &["__pycache__"],
        all: &[Cond::ContainsExt("pyc")],
        any: &[],
        category: Category::BuildArtifact,
        risk: Risk::Safe,
        regen_hint: "regenerated automatically",
        priority: 10,
    },
    Rule {
        id: "js-dist",
        name: "JavaScript build output",
        basenames: &["dist", "build"],
        all: &[Cond::Sibling("package.json"), Cond::GitIgnored],
        any: &[],
        category: Category::BuildArtifact,
        risk: Risk::Review,
        regen_hint: "npm run build",
        priority: 30,
    },
    Rule {
        id: "unity-library",
        name: "Unity Library cache",
        basenames: &["Library"],
        all: &[Cond::Sibling("ProjectSettings")],
        any: &[],
        category: Category::BuildArtifact,
        risk: Risk::Review,
        regen_hint: "Unity reimport (slow)",
        priority: 30,
    },
    Rule {
        id: "mlflow-runs",
        name: "MLflow experiment runs",
        basenames: &["mlruns"],
        all: &[],
        any: &[
            Cond::Sibling("pyproject.toml"),
            Cond::Sibling("requirements.txt"),
            Cond::Sibling("setup.py"),
            Cond::Sibling("MLproject"),
            Cond::Sibling(".git"),
        ],
        category: Category::ProjectData,
        risk: Risk::Danger,
        regen_hint: "not regenerable (experiment results)",
        priority: 10,
    },
];

/// A rule whose static conditions hold. `needs_git` means the rule also
/// requires git-ignored status, which the analyzer resolves per repository.
#[derive(Debug, Clone, Copy)]
pub struct RuleMatch {
    pub rule: &'static Rule,
    pub needs_git: bool,
}

pub fn evaluate(rule: &'static Rule, candidate: &Path) -> Option<RuleMatch> {
    let parent = candidate.parent()?;
    let mut needs_git = false;
    for cond in rule.all {
        match cond {
            Cond::GitIgnored => needs_git = true,
            other => {
                if !check(other, candidate, parent) {
                    return None;
                }
            }
        }
    }
    if !rule.any.is_empty() && !rule.any.iter().any(|c| check(c, candidate, parent)) {
        return None;
    }
    Some(RuleMatch { rule, needs_git })
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn check(cond: &Cond, candidate: &Path, parent: &Path) -> bool {
    match cond {
        Cond::Sibling(name) => exists(&parent.join(name)),
        Cond::Inside(name) => exists(&candidate.join(name)),
        Cond::SiblingPrefix(prefix) => fs::read_dir(parent)
            .map(|rd| {
                rd.flatten()
                    .any(|e| e.file_name().to_string_lossy().starts_with(prefix))
            })
            .unwrap_or(false),
        Cond::ContainsExt(ext) => fs::read_dir(candidate)
            .map(|rd| {
                rd.flatten().any(|e| {
                    e.path()
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case(ext))
                })
            })
            .unwrap_or(false),
        Cond::GitIgnored => true,
    }
}

/// Basename -> ordered rule list. A plain `HashMap<String, Rule>` would let
/// later rules overwrite earlier ones for shared names like `build`/`target`.
pub struct RuleIndex {
    map: HashMap<String, Vec<&'static Rule>>,
    fold_case: bool,
}

impl RuleIndex {
    pub fn builtin() -> Self {
        // Case-insensitive filesystems (Windows, macOS default): fold names.
        Self::from_rules(BUILTIN_RULES, cfg!(any(windows, target_os = "macos")))
    }

    pub fn from_rules(rules: &'static [Rule], fold_case: bool) -> Self {
        let mut map: HashMap<String, Vec<&'static Rule>> = HashMap::new();
        for rule in rules {
            for name in rule.basenames {
                let key = if fold_case {
                    name.to_lowercase()
                } else {
                    (*name).to_string()
                };
                map.entry(key).or_default().push(rule);
            }
        }
        for list in map.values_mut() {
            list.sort_by_key(|r| r.priority); // stable: table order breaks ties
        }
        Self { map, fold_case }
    }

    fn rules_for(&self, name: &str) -> Option<&Vec<&'static Rule>> {
        if self.fold_case {
            self.map.get(&name.to_lowercase())
        } else {
            self.map.get(name)
        }
    }

    /// All rules that match this directory, in priority order. Empty = not a candidate.
    pub fn match_dir(&self, path: &Path, name: &str) -> Vec<RuleMatch> {
        match self.rules_for(name) {
            None => Vec::new(),
            Some(rules) => rules.iter().filter_map(|r| evaluate(r, path)).collect(),
        }
    }
}
