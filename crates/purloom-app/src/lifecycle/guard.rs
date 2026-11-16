#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    New,
    Open,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Save,
    Discard,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Run(Intent),
    Ask(Intent),
    Save { then: Intent },
    Nothing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Idle,
    Asking(Intent),
    Saving(Intent),
}

#[derive(Debug, Default)]
pub struct Guard {
    state: State,
}

impl Guard {
    pub fn request(&mut self, intent: Intent, dirty: bool) -> Step {
        match self.state {
            State::Idle if dirty => {
                self.state = State::Asking(intent);
                Step::Ask(intent)
            }
            State::Idle => Step::Run(intent),
            State::Asking(_) | State::Saving(_) => Step::Nothing,
        }
    }

    pub fn answer(&mut self, choice: Choice) -> Step {
        let State::Asking(then) = self.state else {
            return Step::Nothing;
        };
        match choice {
            Choice::Save => {
                self.state = State::Saving(then);
                Step::Save { then }
            }
            Choice::Discard => {
                self.state = State::Idle;
                Step::Run(then)
            }
            Choice::Cancel => {
                self.state = State::Idle;
                Step::Nothing
            }
        }
    }

    pub fn saved(&mut self, ok: bool) -> Step {
        let State::Saving(then) = self.state else {
            return Step::Nothing;
        };
        self.state = State::Idle;
        if ok {
            Step::Run(then)
        } else {
            Step::Nothing
        }
    }

    pub fn busy(&self) -> bool {
        self.state != State::Idle
    }
}
