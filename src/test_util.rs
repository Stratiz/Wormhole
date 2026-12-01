//! Helpers for unit tests: throwaway project directories.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::project::Project;
use crate::snapshot::{Builder, Snap};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub struct TempProject {
    pub dir: PathBuf,
}

impl TempProject {
    pub fn new(project_json: &str) -> TempProject {
        let dir = std::env::temp_dir().join(format!(
            "wormhole-test-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let project = TempProject { dir };
        project.write("default.project.json", project_json);
        project
    }

    pub fn write(&self, relative: &str, contents: &str) -> &Self {
        let path = self.dir.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
        self
    }

    pub fn read(&self, relative: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.join(relative)).ok()
    }

    pub fn exists(&self, relative: &str) -> bool {
        self.dir.join(relative).exists()
    }

    pub fn load(&self) -> (Project, Snap, Vec<String>) {
        let project = Project::load(&self.dir.join("default.project.json")).unwrap();
        let mut builder = Builder::default();
        let root = builder.build(&project).unwrap();
        (project, root, builder.warnings)
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        crate::resolve::normalize(&self.dir.join(relative))
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn segments(path: &str) -> Vec<String> {
    path.split('/').map(str::to_string).collect()
}
