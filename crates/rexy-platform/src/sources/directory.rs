use super::{Document, HttpSimulation, MeetingNote, Person, Query};
use crate::Result;
use std::sync::Arc;

pub(super) trait DirectoryReader: Send + Sync {
    fn people(&self, name: &str, team: Option<&str>) -> Result<Vec<Person>>;
}

trait DocumentReader: Send + Sync {
    fn documents(&self, sender: Option<&str>) -> Result<Vec<Document>>;
    fn notes(&self, event: &str) -> Result<Vec<MeetingNote>>;
}

#[derive(Clone)]
pub struct DirectorySources(Vec<Arc<dyn DirectoryReader>>);

impl DirectorySources {
    pub(super) fn simulation(source: HttpSimulation) -> Self {
        Self::new(source)
    }

    pub(super) fn new(source: impl DirectoryReader + 'static) -> Self {
        Self(vec![Arc::new(source)])
    }

    pub fn people(&self, name: &str, team: Option<&str>) -> Result<Vec<Person>> {
        collect(&self.0, |source| source.people(name, team))
    }
}

#[derive(Clone)]
pub struct DocumentSources(Vec<Arc<dyn DocumentReader>>);

impl DocumentSources {
    pub(super) fn simulation(source: HttpSimulation) -> Self {
        Self(vec![Arc::new(source)])
    }

    pub fn documents(&self, sender: Option<&str>) -> Result<Vec<Document>> {
        collect(&self.0, |source| source.documents(sender))
    }

    pub fn notes(&self, event: &str) -> Result<Vec<MeetingNote>> {
        collect(&self.0, |source| source.notes(event))
    }
}

fn collect<Source: ?Sized, Item>(
    sources: &[Arc<Source>],
    mut read: impl FnMut(&Source) -> Result<Vec<Item>>,
) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    for source in sources {
        items.extend(read(source)?);
    }
    Ok(items)
}

impl DirectoryReader for HttpSimulation {
    fn people(&self, name: &str, team: Option<&str>) -> Result<Vec<Person>> {
        self.read(&Query::People {
            name: name.into(),
            team: team.map(str::to_owned),
        })
    }
}

impl DocumentReader for HttpSimulation {
    fn documents(&self, sender: Option<&str>) -> Result<Vec<Document>> {
        self.read(&Query::Documents {
            sender: sender.map(str::to_owned),
        })
    }

    fn notes(&self, event: &str) -> Result<Vec<MeetingNote>> {
        self.read(&Query::MeetingNotes {
            event: event.into(),
        })
    }
}
