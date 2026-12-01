//! Pending T3 questions and permission requests for the open thread.
use super::{background, fetch_poll, model, with_state};
use crate::T3InputOption;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use slint::{ModelRc, VecModel};

pub(super) enum Response {
    Answers(Map<String, Value>),
    Approval(String),
}

#[derive(Default)]
pub(super) struct Input {
    id: String,
    form: Option<Form>,
    index: usize,
    sending: bool,
    sent: bool,
}

enum Form {
    Questions(Vec<Question>),
    Approval {
        title: String,
        prompt: String,
        reason: String,
        options: Vec<Approval>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Question {
    id: String,
    header: String,
    question: String,
    options: Vec<Choice>,
    #[serde(default)]
    multi_select: bool,
    allow_custom_answer: Option<bool>,
    initial_answer: Option<String>,
    required: Option<bool>,
    #[serde(skip)]
    custom: String,
    #[serde(skip)]
    selected: Vec<usize>,
}

#[derive(Deserialize)]
struct Choice {
    label: String,
    value: Option<String>,
    description: String,
    preview: Option<String>,
}

#[derive(Deserialize)]
struct Approval {
    decision: String,
    label: String,
    warning: Option<String>,
}

impl Question {
    fn allows_text(&self) -> bool {
        self.allow_custom_answer != Some(false)
    }

    fn answer(&self, custom: &str) -> Option<Value> {
        let text = if self.initial_answer.is_some() {
            custom
        } else {
            custom.trim()
        };
        if self.allows_text() && !text.is_empty() {
            return Some(json!(text));
        }
        let mut selected = self.selected.iter().map(|&i| {
            let choice = &self.options[i];
            choice.value.as_deref().unwrap_or(&choice.label)
        });
        if self.multi_select && !self.selected.is_empty() {
            return Some(json!(selected.collect::<Vec<_>>()));
        }
        selected.next().map(|value| json!(value)).or_else(|| {
            (self.initial_answer.is_some() || self.required == Some(false)).then(|| json!(""))
        })
    }
}

pub(super) fn pending(projection: &Value, preferred: Option<&str>) -> Option<Value> {
    let requests = projection["runtimeRequests"].as_array()?;
    let thread = projection["thread"]["id"].as_str()?;
    let find = |request: &Value| {
        if request["status"] != "pending"
            || !matches!(
                request["responseCapability"]["type"].as_str(),
                Some("live" | "message")
            )
        {
            return None;
        }
        let id = request["id"].as_str()?;
        let kind = match request["kind"].as_str()? {
            "user_input" => "user_input_request",
            "command" | "file-read" | "file-change" | "mcp-elicitation" | "permission" => {
                "approval_request"
            }
            _ => return None,
        };
        let matches = |item: &Value| item["requestId"] == id && item["type"] == kind;
        // The bounded snapshot retains pending cards in turnItems even when
        // their original turns fall outside the visible timeline.
        projection["turnItems"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["threadId"] == thread && matches(item))
            .or_else(|| {
                projection["visibleTurnItems"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|entry| entry["sourceThreadId"] == thread)
                    .map(|entry| &entry["item"])
                    .find(|item| matches(item))
            })
            .cloned()
    };
    preferred
        .and_then(|id| requests.iter().find(|request| request["id"] == id))
        .and_then(find)
        .or_else(|| requests.iter().find_map(find))
}

fn parse(item: &Value) -> Option<Form> {
    match item["type"].as_str()? {
        "user_input_request" => {
            let mut questions: Vec<Question> =
                serde_json::from_value(item["questions"].clone()).ok()?;
            if questions.is_empty() {
                return None;
            }
            for question in &mut questions {
                question.custom = question.initial_answer.clone().unwrap_or_default();
            }
            Some(Form::Questions(questions))
        }
        "approval_request" => {
            let options: Vec<Approval> = if item["options"].is_null() {
                // Defaults used by T3 when a provider omits its own choices.
                [
                    ("accept", "Approve"),
                    ("acceptForSession", "Allow for this session"),
                    ("decline", "Decline"),
                    ("cancel", "Cancel"),
                ]
                .into_iter()
                .map(|(decision, label)| Approval {
                    decision: decision.into(),
                    label: label.into(),
                    warning: None,
                })
                .collect()
            } else {
                serde_json::from_value(item["options"].clone()).ok()?
            };
            if options.is_empty() {
                return None;
            }
            let title = match item["requestKind"].as_str() {
                Some("command") => "Command approval",
                Some("file-read") => "File access approval",
                Some("file-change") => "File change approval",
                Some("mcp-elicitation") => "Tool approval",
                _ => "Permission request",
            };
            Some(Form::Approval {
                title: title.into(),
                prompt: item["prompt"].as_str().unwrap_or_default().into(),
                reason: item["reason"].as_str().unwrap_or_default().into(),
                options,
            })
        }
        _ => None,
    }
}

pub(super) fn update(item: &Value) {
    let id = item["requestId"].as_str().unwrap_or_default();
    if model(|m| m.input.id == id) {
        return;
    }
    if super::with_right(|right| right == "input") {
        super::close_panel();
    }
    let form = parse(item);
    let available = form.is_some();
    model(|m| {
        m.input = Input {
            id: id.into(),
            form,
            ..Default::default()
        }
    });
    with_state(|s| {
        s.set_input_available(available);
        s.set_input_busy(false);
        s.set_input_error("".into());
    });
}

pub(super) fn clear() {
    update(&Value::Null);
}

fn publish() {
    with_state(|s| {
        model(|m| {
            let input = &m.input;
            let Some(form) = &input.form else { return };
            s.set_input_busy(input.sending || input.sent);
            match form {
                Form::Questions(questions) => {
                    let question = &questions[input.index];
                    s.set_input_approval(false);
                    s.set_input_title(question.header.clone().into());
                    s.set_input_sub(
                        format!("Question {} of {}", input.index + 1, questions.len()).into(),
                    );
                    s.set_input_prompt(question.question.clone().into());
                    s.set_input_reason("".into());
                    s.set_input_answer(question.custom.clone().into());
                    s.set_input_custom(question.allows_text());
                    s.set_input_can_skip(question.answer("").is_some());
                    s.set_input_previous(input.index > 0);
                    s.set_input_last(input.index + 1 == questions.len());
                    s.set_input_options(ModelRc::new(VecModel::from(
                        question
                            .options
                            .iter()
                            .enumerate()
                            .map(|(i, option)| T3InputOption {
                                label: option.label.clone().into(),
                                detail: option
                                    .preview
                                    .as_ref()
                                    .map_or_else(
                                        || option.description.clone(),
                                        |preview| format!("{}\n{}", option.description, preview),
                                    )
                                    .into(),
                                selected: question.selected.contains(&i),
                            })
                            .collect::<Vec<_>>(),
                    )));
                }
                Form::Approval {
                    title,
                    prompt,
                    reason,
                    options,
                } => {
                    s.set_input_approval(true);
                    s.set_input_title(title.clone().into());
                    s.set_input_sub("".into());
                    s.set_input_prompt(prompt.clone().into());
                    s.set_input_reason(reason.clone().into());
                    s.set_input_options(ModelRc::new(VecModel::from(
                        options
                            .iter()
                            .map(|option| T3InputOption {
                                label: option.label.clone().into(),
                                detail: option.warning.clone().unwrap_or_default().into(),
                                selected: false,
                            })
                            .collect::<Vec<_>>(),
                    )));
                }
            }
        })
    });
}

pub(super) fn open() {
    if model(|m| m.input.form.is_none() || m.input.sending || m.input.sent) {
        return;
    }
    publish();
    with_state(|s| {
        s.set_keyboard_open(false);
        s.set_right("input".into());
    });
}

pub(super) fn save_draft() {
    with_state(|s| {
        if s.get_right() != "input" {
            return;
        }
        model(|m| {
            if let Some(Form::Questions(questions)) = &mut m.input.form {
                questions[m.input.index].custom = s.get_input_answer().to_string();
            }
        });
    });
}

fn choose(index: usize) {
    if !super::with_right(|r| r == "input") {
        return;
    }
    let approval = model(|m| {
        let input = &mut m.input;
        if input.sending || input.sent {
            return None;
        }
        match input.form.as_mut()? {
            Form::Approval { options, .. } => {
                Some(Response::Approval(options.get(index)?.decision.clone()))
            }
            Form::Questions(questions) => {
                let question = &mut questions[input.index];
                question.options.get(index)?;
                if let Some(pos) = question.selected.iter().position(|&i| i == index) {
                    if question.multi_select {
                        question.selected.remove(pos);
                    }
                } else {
                    if !question.multi_select {
                        question.selected.clear();
                    }
                    question.selected.push(index);
                }
                question.custom.clear();
                None
            }
        }
    });
    if let Some(response) = approval {
        submit(response);
    } else {
        publish();
        with_state(|s| s.set_keyboard_open(false));
    }
}

fn step(previous: bool) {
    if !super::with_right(|r| r == "input") {
        return;
    }
    save_draft();
    let ready = model(|m| {
        let input = &m.input;
        let Some(Form::Questions(questions)) = &input.form else {
            return false;
        };
        let question = &questions[input.index];
        !input.sending && !input.sent && (previous || question.answer(&question.custom).is_some())
    });
    if !ready {
        return;
    }
    let response = model(|m| {
        let input = &mut m.input;
        let Some(Form::Questions(questions)) = &input.form else {
            return None;
        };
        if previous {
            input.index = input.index.saturating_sub(1);
        } else if input.index + 1 < questions.len() {
            input.index += 1;
        } else {
            let mut answers = Map::new();
            for (index, question) in questions.iter().enumerate() {
                let Some(answer) = question.answer(&question.custom) else {
                    input.index = index;
                    return None;
                };
                answers.insert(question.id.clone(), answer);
            }
            return Some(Response::Answers(answers));
        }
        None
    });
    if let Some(response) = response {
        submit(response);
    } else {
        publish();
        with_state(|s| s.set_keyboard_open(false));
    }
}

fn submit(response: Response) {
    let (env, thread, request) = model(|m| {
        m.input.sending = true;
        (m.env(), m.thread_id.clone(), m.input.id.clone())
    });
    with_state(|s| {
        s.set_input_busy(true);
        s.set_input_error("".into());
        s.set_keyboard_open(false);
    });
    background(
        move || {
            let result = env.respond(&thread, &request, response);
            (thread, request, result)
        },
        |(thread, request, result)| {
            if !model(|m| m.thread_id == thread && m.input.id == request) {
                return;
            }
            model(|m| {
                m.input.sending = false;
                m.input.sent = result.is_ok();
                m.last_poll = None;
            });
            match result {
                Ok(()) => {
                    if super::with_right(|r| r == "input") {
                        super::close_panel();
                    }
                }
                Err(error) => with_state(|s| {
                    s.set_input_busy(false);
                    s.set_input_error(error.into());
                }),
            }
            fetch_poll();
        },
    );
}

pub(super) fn wire(state: &crate::T3State) {
    state.on_open_input(open);
    state.on_choose_input(|index| {
        if let Ok(index) = usize::try_from(index) {
            choose(index);
        }
    });
    state.on_step_input(step);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_pending_questions_and_approvals_in_this_thread() {
        let mut projection = json!({
            "thread": { "id": "thread" },
            "runtimeRequests": [
                { "id": "old", "kind": "command", "status": "resolved",
                    "responseCapability": { "type": "live" } },
                { "id": "secret", "kind": "user_input", "status": "pending",
                    "responseCapability": { "type": "live" } },
                { "id": "question", "kind": "user_input", "status": "pending",
                    "responseCapability": { "type": "message" } },
                { "id": "approval", "kind": "command", "status": "pending",
                    "responseCapability": { "type": "live" } },
            ],
            "visibleTurnItems": [
                { "sourceThreadId": "thread", "item": { "type": "approval_request", "requestId": "old" } },
                { "sourceThreadId": "thread", "item": { "type": "secret_request", "requestId": "secret" } },
                { "sourceThreadId": "thread", "item": { "type": "user_input_request", "requestId": "question" } },
            ],
            "turnItems": [
                { "threadId": "thread", "type": "approval_request", "requestId": "approval" },
            ],
        });
        assert_eq!(
            pending(&projection, Some("secret")).unwrap()["requestId"],
            "question"
        );
        assert_eq!(
            pending(&projection, Some("approval")).unwrap()["requestId"],
            "approval"
        );
        projection["visibleTurnItems"][2]["sourceThreadId"] = json!("child");
        projection["runtimeRequests"][3]["responseCapability"]["type"] = json!("not_resumable");
        assert!(pending(&projection, None).is_none());
    }

    #[test]
    fn encodes_choice_values_and_custom_answers() {
        let mut question: Question = serde_json::from_value(json!({
            "id": "options", "header": "Options", "question": "Choose an option",
            "options": [
                {"label": "Local", "value": "lan", "description": "Connect over LAN"},
                {"label": "Tailnet", "description": "Connect over Tailscale"},
            ],
        }))
        .unwrap();
        assert_eq!(question.answer("  "), None);
        question.selected = vec![0];
        assert_eq!(question.answer(""), Some(json!("lan")));
        question.multi_select = true;
        question.selected.push(1);
        assert_eq!(question.answer(""), Some(json!(["lan", "Tailnet"])));
        assert_eq!(question.answer("  Other  "), Some(json!("Other")));
        question.allow_custom_answer = Some(false);
        assert_eq!(question.answer("Other"), Some(json!(["lan", "Tailnet"])));
    }
}
