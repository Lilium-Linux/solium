//! What the configuration says to every scene: what it publishes, read
//! as `Solium.data.<name>`, and its answers to what a scene
//! asked with `Solium.request` (#474). The values are told in the frame after
//! they are set, only the ones that changed, and an answer with them.

use std::collections::{BTreeMap, BTreeSet};

use crate::json::Json;

/// One answer on its way to its scene.
type Answer = (u64, Result<Option<String>, String>);

#[derive(Debug, Default)]
pub(crate) struct Data {
    /// What is published, by name.
    now: BTreeMap<String, Json>,
    /// The names to tell Qt of at the next frame.
    /// `tests::only_a_changed_value_is_told`.
    changed: BTreeSet<String>,
    /// The requests the configuration was told of and has not answered.
    asked: BTreeSet<u64>,
    answers: Vec<Answer>,
}

impl Data {
    /// A value published, or taken away. Whether it changed anything: one
    /// equal to what is there does not.
    /// `tests::only_a_changed_value_is_told`.
    pub(crate) fn publish(&mut self, name: String, value: Option<Json>) -> bool {
        if self.now.get(&name) == value.as_ref() {
            return false;
        }
        match value {
            Some(value) => self.now.insert(name.clone(), value),
            None => self.now.remove(&name),
        };
        self.changed.insert(name);
        true
    }

    /// The configuration is loading again: what it published is its own, and
    /// is gone unless it publishes it again, when nothing changed at all; and
    /// no function of it is left to answer what was asked of it.
    /// `tests::a_reload_takes_away_what_is_not_published_again`.
    pub(crate) fn reloading(&mut self) {
        for (name, _) in std::mem::take(&mut self.now) {
            self.changed.insert(name);
        }
        for id in std::mem::take(&mut self.asked) {
            self.answers.push((
                id,
                Err("the configuration was loaded again before it answered".to_owned()),
            ));
        }
    }

    /// A request the configuration is told of.
    pub(crate) fn asked(&mut self, id: u64) {
        self.asked.insert(id);
    }

    /// What a request came to: for one that was told, and the first time.
    /// `tests::a_request_is_answered_once`.
    pub(crate) fn answer(&mut self, id: u64, outcome: Result<Option<String>, String>) -> bool {
        let waited = self.asked.remove(&id);
        if waited {
            self.answers.push((id, outcome));
        }
        waited
    }

    /// A request nothing is there to answer.
    pub(crate) fn refuse(&mut self, id: u64, why: String) {
        self.answers.push((id, Err(why)));
    }

    /// Tell Qt what changed, and the scenes their answers. A name Qt does not
    /// take, as before it has started, is told again at the next frame.
    pub(crate) fn tell(
        &mut self,
        set: impl Fn(&str, Option<&str>) -> bool,
        answer: impl Fn(u64, Result<Option<&str>, &str>),
    ) {
        if !self.changed.is_empty() {
            let now = &self.now;
            self.changed.retain(|name| {
                let value = now.get(name).map(Json::render);
                !set(name, value.as_deref())
            });
        }
        for (id, outcome) in std::mem::take(&mut self.answers) {
            answer(
                id,
                outcome
                    .as_ref()
                    .map(Option::as_deref)
                    .map_err(String::as_str),
            );
        }
    }
}

impl crate::state::Solium {
    /// What scenes asked for with `Solium.request` since this was last
    /// looked at, told to the configuration as `scene-asked`, and refused
    /// here when nothing listens.
    /// `state::tests::scenes::a_request_nothing_answers_is_refused`.
    pub(crate) fn settle_asks(&mut self) {
        for ask in crate::qml::data::take_asks() {
            if !self.scene_drags(&ask) {
                self.ask(ask);
            }
        }
    }

    pub(crate) fn ask(&mut self, ask: crate::qml::data::Ask) {
        let listens = self
            .scripts
            .as_ref()
            .is_some_and(|scripts| !scripts.down() && scripts.listens_to("scene-asked"));
        let scripts = if listens { self.scripts.take() } else { None };
        let Some(mut scripts) = scripts else {
            self.data.refuse(
                ask.id,
                format!("nothing in the configuration answers {}", ask.action),
            );
            self.redraw = true;
            return;
        };
        let snapshot = self.snapshot();
        self.data.asked(ask.id);
        let outcome = scripts.scene_asked(ask, snapshot);
        self.scripts = Some(scripts);
        self.apply(outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::Data;
    use crate::json::Json;
    use std::cell::RefCell;

    fn told(data: &mut Data) -> Vec<String> {
        let told = RefCell::new(Vec::new());
        data.tell(
            |name, value| {
                told.borrow_mut()
                    .push(format!("{name}={}", value.unwrap_or("-")));
                true
            },
            |id, outcome| told.borrow_mut().push(format!("{id}:{outcome:?}")),
        );
        told.into_inner()
    }

    /// **Only a changed value is told**, once; an equal one is not a change,
    /// and a name Qt did not take is told again.
    #[test]
    fn only_a_changed_value_is_told() {
        let mut data = Data::default();
        assert!(data.publish("net".to_owned(), Some(Json::Bool(true))));
        data.tell(|_, _| false, |_, _| {});
        assert_eq!(told(&mut data), ["net=true"]);
        assert!(!data.publish("net".to_owned(), Some(Json::Bool(true))));
        assert_eq!(told(&mut data), Vec::<String>::new());
        assert!(data.publish("net".to_owned(), None));
        assert_eq!(told(&mut data), ["net=-"]);
        assert!(!data.publish("net".to_owned(), None));
    }

    /// **A reload takes away what is not published again**, and tells each
    /// name as it is once the new configuration has loaded.
    #[test]
    fn a_reload_takes_away_what_is_not_published_again() {
        let mut data = Data::default();
        data.publish("kept".to_owned(), Some(Json::Number(1.0)));
        data.publish("gone".to_owned(), Some(Json::Number(2.0)));
        let _ = told(&mut data);
        data.asked(4);
        data.reloading();
        data.publish("kept".to_owned(), Some(Json::Number(1.0)));
        let told = told(&mut data);
        assert_eq!(told[..2], ["gone=-", "kept=1"]);
        assert!(told[2].starts_with("4:Err"), "{told:?}");
    }

    /// **A request is answered once**, and only one that was made.
    #[test]
    fn a_request_is_answered_once() {
        let mut data = Data::default();
        data.asked(1);
        assert!(data.answer(1, Ok(None)));
        assert!(!data.answer(1, Ok(Some("2".to_owned()))));
        assert!(!data.answer(9, Ok(None)));
        assert_eq!(told(&mut data), ["1:Ok(None)"]);
    }
}
