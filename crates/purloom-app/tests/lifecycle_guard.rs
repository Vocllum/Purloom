use purloom_app::lifecycle::{Choice, Guard, Intent, Step};

const INTENTS: [Intent; 3] = [Intent::New, Intent::Open, Intent::Close];

const FLOWS: &str = "\
clean                     => run | idle
clean clean               => run run | idle
dirty                     => ask | busy
dirty save                => ask save | busy
dirty save ok             => ask save run | idle
dirty save failed         => ask save nothing | idle
dirty save failed dirty   => ask save nothing ask | busy
dirty discard             => ask run | idle
dirty cancel              => ask nothing | idle
dirty cancel dirty        => ask nothing ask | busy
dirty other               => ask nothing | busy
dirty other-clean         => ask nothing | busy
dirty other discard       => ask nothing run | idle
dirty save other ok       => ask save nothing run | idle
dirty save other-clean ok => ask save nothing run | idle
dirty save discard        => ask save nothing | busy
dirty save cancel         => ask save nothing | busy
dirty save save           => ask save nothing | busy
dirty save ok ok          => ask save run nothing | idle
dirty discard ok          => ask run nothing | idle
dirty cancel save         => ask nothing nothing | idle
dirty ok                  => ask nothing | busy
dirty failed              => ask nothing | busy
save                      => nothing | idle
discard                   => nothing | idle
cancel                    => nothing | idle
ok                        => nothing | idle
failed                    => nothing | idle";

#[test]
fn the_flows_of_the_guard_for_every_intent() {
    for (index, intent) in INTENTS.into_iter().enumerate() {
        let other = INTENTS[(index + 1) % 3];
        for line in FLOWS.lines() {
            let (script, rest) = line.split_once("=>").unwrap();
            let (outputs, state) = rest.split_once('|').unwrap();
            let mut guard = Guard::default();
            let steps: Vec<Step> = script
                .split_whitespace()
                .map(|event| match event {
                    "dirty" => guard.request(intent, true),
                    "clean" => guard.request(intent, false),
                    "other" => guard.request(other, true),
                    "other-clean" => guard.request(other, false),
                    "save" => guard.answer(Choice::Save),
                    "discard" => guard.answer(Choice::Discard),
                    "cancel" => guard.answer(Choice::Cancel),
                    "ok" => guard.saved(true),
                    "failed" => guard.saved(false),
                    unknown => panic!("{unknown}"),
                })
                .collect();
            let expected: Vec<Step> = outputs
                .split_whitespace()
                .map(|word| match word {
                    "ask" => Step::Ask(intent),
                    "run" => Step::Run(intent),
                    "save" => Step::Save { then: intent },
                    "nothing" => Step::Nothing,
                    unknown => panic!("{unknown}"),
                })
                .collect();
            assert_eq!(steps, expected, "{line} {intent:?}");
            assert_eq!(guard.busy(), state.trim() == "busy", "{line} {intent:?}");
        }
    }
}
