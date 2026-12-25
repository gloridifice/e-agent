use anyhow::ensure;
use e_runtime::{agent::Question, QuestionAnswer};
use std::fmt::Write;

pub(crate) fn validate(questions: &[Question], answers: &[QuestionAnswer]) -> anyhow::Result<()> {
    ensure!(
        questions.len() == answers.len()
            && questions.iter().all(|question| {
                let mut matching = answers.iter().filter(|answer| answer.id == question.id);
                matching.next().is_some_and(|answer| {
                    let choices = question.options.as_deref().unwrap_or_default();
                    (question.multi_select || answer.selected.len() <= 1)
                        && answer.selected.iter().enumerate().all(|(i, label)| {
                            choices.iter().any(|option| option.label == *label)
                                && !answer.selected[..i].contains(label)
                        })
                        && match &answer.custom {
                            Some(text) => {
                                (choices.is_empty() || question.allow_other)
                                    && !text.trim().is_empty()
                            }
                            None => !answer.selected.is_empty(),
                        }
                }) && matching.next().is_none()
            }),
        "Answer each pending question with its listed choices or permitted text"
    );
    Ok(())
}

pub(crate) fn follow_up(questions: &[Question], answers: &[QuestionAnswer]) -> String {
    let mut text = String::from("Answers to your questions:\n");
    for (i, question) in questions.iter().enumerate() {
        let answer = answers
            .iter()
            .find(|answer| answer.id == question.id)
            .expect("validated answers");
        let value = answer
            .selected
            .iter()
            .map(String::as_str)
            .chain(answer.custom.as_deref())
            .collect::<Vec<_>>()
            .join("; ");
        let _ = writeln!(text, "{}. {}: {value}", i + 1, question.question);
    }
    text
}
