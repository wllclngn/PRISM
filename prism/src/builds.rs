//! What an arm's command builds: Each program --builds names, and the tree
//! it was built from, which a later run of the program then names. The tree
//! is the folder the command starts in, named only where nothing in it
//! changed while the command ran, or the copy --freeze took of it, which is
//! the command's alone.

use std::path::{Path, PathBuf};

use prism_arms::built::{self, Found};
use prism_bench::{Build, Tree};
use prism_core::tree::Frozen;
use prism_core::user::User;
use prism_records::Layout;

/// Where what PRISM saw built is set down, until a boot clears it.
pub fn place(me: &User) -> PathBuf {
    Layout::for_user(me).tmp.join("built")
}

/// What a run's rows say of the tree `made`.
pub fn tree(made: prism_arms::old::Made) -> Tree {
    Tree { digest: made.tree, commit: made.commit, dirty: made.dirty }
}

pub struct Builds<'a> {
    programs: &'a [PathBuf],
    folder: PathBuf,
    /// Whether the command finds the folder as it was sent.
    sent: bool,
    found: Found,
}

impl<'a> Builds<'a> {
    /// The folder a command that builds `programs` starts in, read ahead of
    /// any wait: Refused where git sees none. None where it builds none.
    pub fn of(programs: &'a [PathBuf], taken: &[Frozen], me: &User) -> Result<Option<Builds<'a>>, String> {
        if programs.is_empty() {
            return Ok(None);
        }
        let folder = std::env::current_dir().map_err(|e| format!("the folder PRISM runs in: {e}"))?;
        let copy = taken.iter().find(|copy| folder.starts_with(&copy.folder));
        let found = copy.map_or_else(|| Found::now(&folder, me), |copy| Found::sent(copy, me))?;
        Ok(Some(Builds { programs, folder, sent: copy.is_some(), found }))
    }

    /// The command starts now, on the folder as it stands or as it was sent.
    pub fn starts(&mut self, me: &User) -> Result<(), String> {
        if !self.sent {
            self.found = Found::now(&self.folder, me)?;
        }
        Ok(())
    }

    /// What the command built, each program set down with its tree, now that
    /// it has ended and passed.
    pub fn ended(&self, me: &User) -> Result<Vec<(&'a Path, Build)>, String> {
        if !self.sent {
            let changed = self.found.changed(&Found::now(&self.folder, me)?);
            if !changed.is_empty() {
                let some = crate::old::some_of(&changed);
                return Err(format!("no tree is named for what it built, since these changed while it ran: {some}. --freeze . builds the folder as it stands when the arm is sent"));
            }
        }
        let made = &self.found.made;
        let set_down = |program: &'a PathBuf| {
            let binary = built::set_down(program, made, &place(me), me)?;
            Ok((program.as_path(), Build { binary, tree: Some(tree(made.clone())), ..Build::default() }))
        };
        self.programs.iter().map(set_down).collect()
    }
}
