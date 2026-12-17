use std::{
    future::{pending, Future},
    pin::Pin,
};

use crossterm::event::{MouseButton, MouseEventKind};
use e_runtime::session_diagnostics::{self as timing, Phase as Diagnostic, Span, Work};
use e_tui::{
    event::PointerEvent,
    runtime::sessions::SideSessionCommand,
    ui::screen::{self, ScreenLayout},
    viewport::{ConversationSplit, ConversationViewport},
};
use ratatui::{
    layout::Rect,
    widgets::{Block, Borders, Clear, Paragraph},
};

use super::*;

#[cfg(test)]
mod tests;

type Attaching<'a> = Pin<Box<dyn Future<Output = anyhow::Result<Attachment>> + 'a>>;

struct Pane<'a> {
    client: Client,
    presentation: Presentation,
    opening: Option<Attaching<'a>>,
    opening_owner: Option<(ConversationId, u64, Option<Binding>)>,
    draft_touched: bool,
    reconnecting: Option<Attaching<'a>>,
    uncertain: Option<String>,
    reopening: Option<Attaching<'a>>,
    picker: Option<Picker>,
    models: Option<models::Updates>,
    spinner: Option<Instant>,
    first_content: Option<Span>,
    content_seen: bool,
}

enum PaneEvent {
    Message(std::io::Result<Delivery>),
    Opened(anyhow::Result<Attachment>),
    Reconnected(anyhow::Result<Attachment>),
    Reopened(anyhow::Result<Attachment>),
    Shell(EffectResult),
    File(Result<(), String>),
    Models(Option<models::Update>),
    ModelTimeout,
    Picker(u64, crate::resume_picker::Update),
}

async fn wait_attachment(job: &mut Option<Attaching<'_>>) -> anyhow::Result<Attachment> {
    match job {
        Some(job) => job.await,
        None => pending().await,
    }
}

impl<'a> Pane<'a> {
    fn new(client: Client) -> Self {
        Self {
            client,
            presentation: Presentation::default(),
            opening: None,
            opening_owner: None,
            draft_touched: false,
            reconnecting: None,
            uncertain: None,
            reopening: None,
            picker: None,
            models: None,
            spinner: None,
            first_content: None,
            content_seen: false,
        }
    }

    fn refresh(&mut self, endpoint: &'a Endpoint, split: bool) {
        let client = &mut self.client;
        Picker::sync(
            &mut self.picker,
            &client.state,
            Some(endpoint.state_dir()),
            || (client.conversation.clone(), client.cwd.clone()),
        );
        if let Some(resume) = client.disconnected.take() {
            client.shell.runner.cancel_active();
            client.shell.hold = None;
            client.mcp_replies.clear();
            client.mcp_summaries.clear();
            client.branch_reply.take();
            if std::mem::take(&mut client.choosing_branch) {
                client.branch_choices = Some(Err(anyhow::anyhow!(
                    "Source disconnected while loading fork choices"
                )));
            }
            self.uncertain = client.pending.take().map(|pending| {
                let message = match pending.request {
                    PendingRequest::WaitingForModels { .. } => {
                        "Disconnected before model discovery finished; nothing was sent.".into()
                    }
                    PendingRequest::Sent(id) => {
                        format!("Request {id} has no reply; outcome unknown. It was not retried.")
                    }
                };
                client.recover_draft(pending, message)
            });
            let mcp_pending = {
                let mut state = client.state.lock().unwrap();
                state.session.history_loading = false;
                state.mcp.take().is_some_and(|menu| menu.pending.is_some())
            };
            if mcp_pending {
                client.notice("MCP panel closed on disconnect; the operation was not retried.");
            }
            client.notice(match &self.uncertain {
                Some(message) => format!("Shared session disconnected; reconnecting… {message}"),
                None => "Shared session disconnected; reconnecting…".into(),
            });
            self.reconnecting = Some(Box::pin(reconnect(endpoint, resume)));
        }
        let mut state = client.state.lock().unwrap();
        let arguments: Option<&'static [&'static str]> = if split {
            Some(&["close", "swap"])
        } else if client.backend == BackendId::Pi
            && client.control.controller
            && client.subscription.is_some()
        {
            Some(&["new", "fork", "clone"])
        } else if client.control.controller
            && client.subscription.is_some()
            && (client.backend != BackendId::Dsh || client.binding.is_some())
        {
            Some(&["fork", "clone"])
        } else {
            None
        };
        state.side_sessions_available = arguments.is_some();
        let side = state
            .catalogs
            .integrated_commands
            .iter()
            .position(|command| command.name == "side");
        if state.catalogs.side_arguments != arguments || side.is_some() != arguments.is_some() {
            state.catalogs.side_arguments = arguments;
            if let Some(index) = side {
                state.catalogs.integrated_commands.remove(index);
            }
            if let Some(arguments) = arguments {
                let description =
                    e_tui::i18n::tr(state.config.language, "command.side.description").to_owned();
                state
                    .catalogs
                    .integrated_commands
                    .push(e_runtime::agent::CommandDescriptor {
                        name: "side".into(),
                        description,
                        input_hint: Some(format!("[{}]", arguments.join("|"))),
                    });
            }
        }
        client.children.show(&mut state);
    }

    fn probe(&mut self, endpoint: &Endpoint, executable: Option<(BackendId, PathBuf)>) {
        self.models = Some(models::probe(
            endpoint.state_dir().to_owned(),
            self.client.cwd.clone(),
            executable,
            self.client.config.agents.clone(),
        ));
    }

    async fn next(&mut self) -> PaneEvent {
        let model_deadline = self.client.model_deadline();
        tokio::select! {
            _ = wait_for_deadline(model_deadline) => PaneEvent::ModelTimeout,
            msg = async { self.client.subscription.as_mut().unwrap().next().await }, if self.client.subscription.is_some() => PaneEvent::Message(msg),
            result = wait_attachment(&mut self.opening) => PaneEvent::Opened(result),
            result = wait_attachment(&mut self.reconnecting) => PaneEvent::Reconnected(result),
            result = wait_attachment(&mut self.reopening) => PaneEvent::Reopened(result),
            result = self.client.shell.runner.next() => PaneEvent::Shell(result),
            result = self.client.file_opener.finish() => PaneEvent::File(result),
            result = async { self.models.as_mut().unwrap().recv().await }, if self.models.is_some() => PaneEvent::Models(result),
            (generation, update) = Picker::next(&mut self.picker) => PaneEvent::Picker(generation, update),
        }
    }

    async fn apply(
        &mut self,
        event: PaneEvent,
        endpoint: &Endpoint,
        drafts: &mut Option<Drafts>,
        private_inputs: &mut HashMap<ConversationId, InputState>,
    ) -> anyhow::Result<bool> {
        if self.client.diagnostics.enabled() {
            self.observe_first_content(&event);
        }
        let client = &mut self.client;
        match event {
            PaneEvent::Message(Ok(Delivery {
                message: msg,
                request,
                token,
            })) => {
                let prompt_reply = matches!(msg, ServerMessage::Reply { .. })
                    && client
                        .pending
                        .as_ref()
                        .is_some_and(|pending| pending.prompt.is_some());
                let effect = match client.inbound(msg, request) {
                    Ok(effect) => effect,
                    Err(error) => {
                        self.first_content = None;
                        client.disconnect();
                        client.error(format!("Could not apply session update: {error:#}"));
                        return Ok(false);
                    }
                };
                client
                    .subscription
                    .as_mut()
                    .context("missing subscription")?
                    .commit(token)?;
                match effect {
                    Some(AfterCommit::Actions(actions)) => {
                        if client.effects(actions).await? {
                            return Ok(true);
                        }
                    }
                    Some(AfterCommit::Shell(key, shell, error)) => {
                        client.local_shell_reply(key, shell, error).await
                    }
                    None => (),
                }
                if prompt_reply {
                    client.try_checkpoint_draft(drafts.as_mut());
                }
            }
            PaneEvent::Message(Err(error)) if session_client::reconnectable(&error) => {
                client.disconnect()
            }
            PaneEvent::Message(Err(error)) => return Err(error.into()),
            PaneEvent::Opened(attachment) => {
                self.opening = None;
                self.opening_owner = None;
                let result = match attachment {
                    Ok(mut attached) => {
                        if self.draft_touched {
                            if let Some(branch) = &mut attached.branch {
                                branch.editor = None;
                            }
                        }
                        client.install_new_side(attached).await
                    }
                    Err(error) => Err(error),
                };
                match result {
                    Ok(()) => (),
                    Err(error) => {
                        client.error(format!("Could not open the side conversation: {error:#}"))
                    }
                }
                let mut state = client.state.lock().unwrap();
                state.side_session_opening = false;
                state.side_session_failed = client.subscription.is_none();
            }
            PaneEvent::Reconnected(result) => {
                self.reconnecting = None;
                match result {
                    Ok(attachment) => {
                        client.install_reconnect(attachment).await?;
                        client.notice(format!(
                            "Shared session reconnected · {}",
                            role(client.control)
                        ));
                    }
                    Err(error) => client.error(format!(
                        "Could not reconnect: {error:#}. Reopen with resume {}.",
                        client.conversation.as_str()
                    )),
                }
                if let Some(message) = self.uncertain.take() {
                    client.error(message);
                }
            }
            PaneEvent::Reopened(result) => {
                self.reopening = None;
                client.switching = false;
                let replacement = match result {
                    Ok(attached) => {
                        new_client(
                            attached,
                            client.config.clone(),
                            client.themes.clone(),
                            drafts.as_mut(),
                            private_inputs,
                        )
                        .await
                    }
                    Err(error) => Err(error),
                };
                match replacement {
                    Ok(replacement) => {
                        if let Err(error) = client.checkpoint_draft(drafts.as_mut()) {
                            replacement.error(format!(
                                "Could not save the previous private draft: {error}"
                            ));
                        }
                        let input =
                            std::mem::take(&mut client.state.lock().unwrap().interaction).input;
                        private_inputs.insert(client.conversation.clone(), input);
                        let width = client.state.lock().unwrap().parallel_preview_width;
                        replacement.state.lock().unwrap().parallel_preview_width = width;
                        *self = Self::new(replacement);
                        self.probe(endpoint, None);
                    }
                    Err(error) => client.error(format!("Could not reopen conversation: {error:#}")),
                }
            }
            PaneEvent::Shell(result) => client.complete_local_shell(result).await,
            PaneEvent::File(Err(error)) => client.error(error),
            PaneEvent::File(Ok(())) => {}
            PaneEvent::ModelTimeout | PaneEvent::Models(None) => {
                if matches!(event, PaneEvent::Models(None)) {
                    self.models = None;
                }
                client
                    .qualify_startup(&e_tui::model_picker::ModelDiscovery::Unavailable {
                        reason: "Model discovery did not finish".into(),
                    })
                    .await?;
            }
            PaneEvent::Models(Some(models::Update::Agents(agents))) => {
                if !agents.contains(client.backend) {
                    client.startup_effort = None;
                    if client.waiting_for_models() {
                        client.cancel_unsent("Agent disabled; nothing was sent");
                    }
                }
                client.config.agents = agents.clone();
                let mut state = client.state.lock().unwrap();
                if client
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.backend != client.backend && !agents.contains(s.backend))
                {
                    client.selection = None;
                    state.set_pending_model_route(Some(route_intent(
                        client.backend,
                        client.route.clone(),
                    )));
                }
                state.update_agents(agents);
            }
            PaneEvent::Models(Some(models::Update::Models(backend, result))) => {
                if backend == client.backend {
                    client.qualify_startup(&result).await?;
                }
                client
                    .state
                    .lock()
                    .unwrap()
                    .publish_model_discovery(backend, result);
            }
            PaneEvent::Picker(generation, update) => {
                Picker::apply(&client.state, generation, update)
            }
        }
        Ok(false)
    }

    fn observe_first_content(&mut self, event: &PaneEvent) {
        use e_runtime::agent::TimelineFact;
        match event {
            PaneEvent::Message(Err(_)) | PaneEvent::Reconnected(_) => {
                self.first_content = None;
                self.content_seen = false;
            }
            PaneEvent::Message(Ok(Delivery {
                message: ServerMessage::Update { update, .. },
                ..
            })) => match update {
                Update::Binding(_) => {
                    self.first_content = None;
                    self.content_seen = false;
                }
                Update::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
                    match &record.fact {
                        TimelineFact::RunStarted | TimelineFact::TurnStart => {
                            self.first_content = None;
                            self.content_seen = false;
                        }
                        TimelineFact::AssistantChunk { text, .. }
                        | TimelineFact::AssistantMessage { text, .. }
                            if !self.content_seen && !text.is_empty() =>
                        {
                            self.content_seen = true;
                            self.first_content =
                                Some(self.client.diagnostics.span(Diagnostic::FirstContent));
                        }
                        _ => (),
                    }
                }
                _ => (),
            },
            _ => (),
        }
    }

    async fn flush_startup_queue(&mut self) -> anyhow::Result<()> {
        let client = &mut self.client;
        if client.subscription.is_some()
            && client.control.controller
            && !client.switching
            && client.pending.is_none()
            && client.queued.is_empty()
        {
            let next = client
                .state
                .lock()
                .unwrap()
                .interaction
                .queue
                .take_next(false);
            if let Some(next) = next {
                client
                    .prompt(next.prompt, PromptDelivery::AfterTurn)
                    .await?;
            }
        }
        Ok(())
    }

    async fn navigate(
        &mut self,
        endpoint: &'a Endpoint,
        executable: Option<&(BackendId, PathBuf)>,
        sibling: Option<&ConversationId>,
    ) {
        let client = &mut self.client;
        let (new, resume) = {
            let mut state = client.state.lock().unwrap();
            (
                std::mem::take(&mut state.open_new_conversation),
                state.resume_conversation.take(),
            )
        };
        if self.opening.is_some() && (new || resume.is_some()) {
            return client.error("Wait for the side conversation to open");
        }
        let target = if let Some(id) = resume {
            if sibling.is_some_and(|sibling| sibling.as_str() == id) {
                return client.error("That conversation is already open in the other pane");
            }
            client.reopen_target(&id)
        } else if !new {
            return;
        } else if client.switching
            || client.pending.is_some()
            || client.local_shell_busy()
            || !client.state.lock().unwrap().is_fully_idle()
            || !client.queued.is_empty()
        {
            Err(anyhow::anyhow!(
                "Wait for current work before opening a new conversation"
            ))
        } else {
            fresh_target(
                None,
                vec![],
                Some(endpoint.state_dir().to_owned()),
                false,
                client.cwd.clone(),
                client.backend,
                executable,
            )
            .await
            .map(Some)
        };
        match target {
            Ok(Some(target)) => {
                client.switching = true;
                self.reopening = Some(Box::pin(attach(endpoint, target)));
            }
            Ok(None) => {}
            Err(error) => client.error(format!("Could not reopen conversation: {error:#}")),
        }
    }

    fn presentation_deadline(&mut self, now: Instant) -> Option<Instant> {
        let state = self.client.state.lock().unwrap();
        if animation_active(&state, now) {
            self.spinner.get_or_insert(now);
        } else {
            self.spinner = None;
        }
        [
            self.spinner,
            state.reveal_deadline(),
            state
                .interaction
                .notice
                .deadline(self.client.config.copy_toast_secs),
            state.file_link_deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    async fn animate(&mut self, now: Instant) -> anyhow::Result<bool> {
        let action = {
            let mut state = self.client.state.lock().unwrap();
            if self.spinner.is_some_and(|deadline| deadline <= now) {
                tick_spinners(&mut state, now);
                self.spinner = Some(now + animation_interval(self.client.config.spinner_frame_ms));
            }
            state.tick_reveals(now);
            state
                .interaction
                .notice
                .expire(self.client.config.copy_toast_secs, now);
            state.take_file_link_copy(now)
        };
        match action {
            Some(action) => self.client.effects(vec![action]).await,
            None => Ok(false),
        }
    }

    async fn detach(mut self, drafts: Option<&mut Drafts>) -> anyhow::Result<()> {
        self.client.shell.runner.shutdown().await;
        if let Some(subscription) = self.client.subscription.take() {
            let _ = subscription.detach().await;
        }
        self.client.checkpoint_draft(drafts)
    }
}

enum OpenSide {
    New,
    Branch(BranchPoint),
    ChooseFork,
}

struct ForkChooser {
    owner: ConversationId,
    choices: Vec<BranchChoice>,
    selected: usize,
    reply: tokio::sync::oneshot::Sender<anyhow::Result<BranchResult>>,
}

struct Workspace<'a> {
    main: Pane<'a>,
    side: Option<Pane<'a>>,
    focus_side: bool,
    split: ConversationSplit,
    confirming: bool,
    preview_fullscreen: bool,
    fork_chooser: Option<ForkChooser>,
}

impl<'a> Workspace<'a> {
    fn focused(&mut self) -> &mut Pane<'a> {
        if self.focus_side {
            self.side.as_mut().unwrap()
        } else {
            &mut self.main
        }
    }

    fn modal(&mut self) -> bool {
        let client = &self.focused().client;
        if client.confirming_recovery() || client.workspace_trust.is_some() {
            return true;
        }
        let state = self.focused().client.state.lock().unwrap();
        state.interaction.help_visible
            || state.mcp.is_some()
            || state
                .interaction
                .approval
                .as_ref()
                .is_some_and(|card| card.review.is_some())
    }

    fn layout(&mut self, area: Rect) -> Option<Rect> {
        if self.side.is_none() {
            self.main.client.state.lock().unwrap().viewport = None;
            return None;
        }
        let modal = self.modal();
        let (main, preview, reading) = {
            let state = self.focused().client.state.lock().unwrap();
            let (main, preview) = match screen::layout(
                area,
                state.message_pane_percent(),
                state.preview_fullscreen() && state.history_page.is_none(),
            ) {
                ScreenLayout::MainOnly(main) => (Some(main), None),
                ScreenLayout::Split { main, preview } => (Some(main), Some(preview)),
                ScreenLayout::PreviewOnly(preview) => (None, Some(preview)),
            };
            (main, preview, state.reading.is_some())
        };
        let split_area = (!reading && !modal)
            .then_some(main)
            .flatten()
            .filter(|area| area.width >= ConversationSplit::MIN_WIDTH);
        if split_area.is_none() || self.confirming {
            self.split.cancel();
        }
        let divided = split_area.and_then(|area| self.split.layout(area));
        for (index, pane) in std::iter::once(&mut self.main)
            .chain(self.side.iter_mut())
            .enumerate()
        {
            let focused = (index == 1) == self.focus_side;
            let main = divided
                .map(|(left, right)| if index == 0 { left } else { right })
                .or_else(|| focused.then_some(main).flatten());
            pane.client.state.lock().unwrap().viewport = Some(ConversationViewport {
                main,
                preview: focused.then_some(preview).flatten(),
                focused,
                resize_percent: if self.split.is_active() {
                    divided.zip(main).map(|((left, right), rect)| {
                        ((u32::from(rect.width) * 10_000) / u32::from(left.width + right.width))
                            as u16
                    })
                } else {
                    None
                },
            });
        }
        split_area
    }

    fn check_opening_owner(pane: &mut Pane<'_>, source: Option<&Pane<'_>>) {
        let Some((id, generation, binding)) = &pane.opening_owner else {
            return;
        };
        if source.is_some_and(|source| {
            let client = &source.client;
            client.conversation == *id
                && client.subscription.is_some()
                && client.control.controller
                && client.control.generation == *generation
                && client.binding == *binding
        }) {
            return;
        }
        pane.opening = None;
        pane.opening_owner = None;
        {
            let mut state = pane.client.state.lock().unwrap();
            state.side_session_opening = false;
            state.side_session_failed = true;
        }
        pane.client
            .error("Side branch was not attached because its source changed or disconnected");
    }

    fn refresh_fork_chooser(&mut self) {
        let Some(chooser) = &mut self.fork_chooser else {
            return;
        };
        let owner = std::iter::once(&mut self.main)
            .chain(self.side.iter_mut())
            .find(|pane| pane.client.conversation == chooser.owner);
        match owner.and_then(|pane| pane.client.branch_choices.take()) {
            Some(Ok(choices)) => chooser.choices = choices,
            Some(Err(error)) => {
                let chooser = self.fork_chooser.take().unwrap();
                let _ = chooser.reply.send(Err(error));
            }
            None => {}
        }
    }

    async fn fork_key(
        chooser: &mut Option<ForkChooser>,
        client: &mut Client,
        event: &Event,
    ) -> anyhow::Result<bool> {
        let Some(current) = chooser
            .as_mut()
            .filter(|chooser| chooser.owner == client.conversation)
        else {
            return Ok(false);
        };
        let Event::Key(key) = event else {
            return Ok(matches!(event, Event::Paste(_) | Event::Mouse(_)));
        };
        if key.kind == KeyEventKind::Release {
            return Ok(true);
        }
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                current.selected = current.selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                current.selected =
                    (current.selected + 1).min(current.choices.len().saturating_sub(1))
            }
            KeyCode::Esc => {
                let cancelled = chooser.take().unwrap();
                let _ = cancelled
                    .reply
                    .send(Err(anyhow::anyhow!("Side fork cancelled")));
            }
            KeyCode::Enter => {
                if let Some(choice) = current.choices.get(current.selected) {
                    let point = BranchPoint::BeforeUser {
                        sequence: choice.sequence,
                    };
                    let confirmed = chooser.take().unwrap();
                    if client.control.controller
                        && client.subscription.is_some()
                        && client.pending.is_none()
                    {
                        client.branch_reply = Some(confirmed.reply);
                        client.request(Some(Action::Branch { point }), None).await?;
                    } else {
                        let _ = confirmed.reply.send(Err(anyhow::anyhow!(
                            "The fork source is no longer controlled by this pane"
                        )));
                    }
                }
            }
            _ => {}
        }
        Ok(true)
    }

    fn draw_fork(&self, frame: &mut ratatui::Frame) -> bool {
        let Some(chooser) = &self.fork_chooser else {
            return false;
        };
        let Some(owner) = std::iter::once(&self.main)
            .chain(self.side.iter())
            .find(|pane| pane.client.conversation == chooser.owner)
        else {
            return false;
        };
        let state = owner.client.state.lock().unwrap();
        let Some(main) = state.viewport.and_then(|view| view.main) else {
            return false;
        };
        let height = main
            .height
            .min((chooser.choices.len() + 2).clamp(3, 12) as u16);
        let area = Rect::new(
            main.x,
            main.y + (main.height - height) / 2,
            main.width,
            height,
        );
        let rows = usize::from(height.saturating_sub(2));
        let offset = (chooser.selected + 1).saturating_sub(rows);
        let text = if chooser.choices.is_empty() {
            "Loading saved messages…".into()
        } else {
            chooser
                .choices
                .iter()
                .enumerate()
                .skip(offset)
                .take(rows)
                .map(|(i, choice)| {
                    format!(
                        "{} {}",
                        if i == chooser.selected { ">" } else { " " },
                        choice.label
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        e_tui::ui::suppress_graphics(area);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(text).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title("Fork before message · Enter / Esc"),
            ),
            area,
        );
        state.viewport.is_some_and(|view| view.focused)
    }

    fn draw(&mut self, terminal: &mut TerminalOwner) -> anyhow::Result<()> {
        let mut main = None;
        let mut side = None;
        let mut submit = None;
        let mut overlay = false;
        let result = terminal.draw(|frame| {
            let geometry = self.main.client.diagnostics.span(Diagnostic::Layout);
            self.layout(frame.area());
            geometry.finish(true);
            let cursor = if self.focus_side {
                main = self.main.render(frame, false);
                side = self.focused().render(frame, true);
                side.as_ref().and_then(|output| output.cursor)
            } else {
                side = self
                    .side
                    .as_mut()
                    .and_then(|pane| pane.render(frame, false));
                main = self.main.render(frame, true);
                main.as_ref().and_then(|output| output.cursor)
            };
            let chooser_focused = self.draw_fork(frame);
            let confirming = self.confirming || self.focused().client.confirming_recovery();
            let client = &mut self.focused().client;
            overlay = chooser_focused || confirming || client.workspace_trust.is_some();
            let cursor = if let Some((review, view)) =
                client.workspace_trust.as_mut().filter(|_| !confirming)
            {
                view.render(frame, &review.workspace, &client.config, &client.theme);
                None
            } else if confirming {
                let area = frame.area();
                let (message, width, height) = if self.confirming {
                    (
                        "Detach from this busy conversation? [y/N]".to_owned(),
                        56,
                        3,
                    )
                } else {
                    let language = self.focused().client.config.language;
                    (e_tui::i18n::tr(language, "recovery.confirm"), 72, 7)
                };
                let width = area.width.min(width);
                let height = area.height.min(height);
                let rect = Rect::new(
                    area.x + (area.width - width) / 2,
                    area.y + (area.height - height) / 2,
                    width,
                    height,
                );
                e_tui::ui::suppress_graphics(rect);
                frame.render_widget(Clear, rect);
                frame.render_widget(
                    Paragraph::new(message)
                        .wrap(ratatui::widgets::Wrap { trim: true })
                        .block(Block::default().borders(Borders::ALL)),
                    rect,
                );
                None
            } else if chooser_focused {
                None
            } else {
                cursor
            };
            submit = Some(self.main.client.diagnostics.span(Diagnostic::FrameSubmit));
            cursor
        });
        if let Some(span) = submit {
            span.finish(result.is_ok());
        }
        result?;
        timing::count(Work::Frame, 1);
        if let Some(output) = main {
            self.main.commit_frame(output.presentation, !overlay);
        }
        if let Some(output) = side {
            self.side
                .as_mut()
                .unwrap()
                .commit_frame(output.presentation, !overlay);
        }
        Ok(())
    }

    async fn close_focused(
        &mut self,
        drafts: &mut Option<Drafts>,
        private_inputs: &mut HashMap<ConversationId, InputState>,
    ) {
        self.fork_chooser.take();
        let Some(side) = self.side.take() else {
            return;
        };
        let mut removed = if self.focus_side {
            side
        } else {
            std::mem::replace(&mut self.main, side)
        };
        self.focus_side = false;
        self.split = ConversationSplit::default();
        {
            let mut state = self.main.client.state.lock().unwrap();
            state.parallel_preview_width = None;
            state.preview.fullscreen = self.preview_fullscreen;
            state.viewport = None;
        }
        if removed.client.attached {
            if let Some(pending) = removed.client.pending.take_if(|p| p.prompt.is_some()) {
                removed.client.recover_draft(pending, String::new());
            }
            let input = removed
                .client
                .state
                .lock()
                .unwrap()
                .interaction
                .input
                .clone();
            private_inputs.insert(removed.client.conversation.clone(), input);
        }
        if let Err(error) = removed.detach(drafts.as_mut()).await {
            self.main
                .client
                .error(format!("Could not save the closed pane's draft: {error}"));
        }
    }

    fn request_close(&mut self) -> bool {
        let client = &self.focused().client;
        let busy = {
            let state = client.state.lock().unwrap();
            !state.is_fully_idle() || !state.interaction.queue.is_empty()
        };
        self.confirming = busy
            || client.pending.is_some()
            || client.local_shell_busy()
            || !client.queued.is_empty();
        !self.confirming
    }

    async fn open_side(
        &mut self,
        endpoint: &'a Endpoint,
        width: u16,
        executable: Option<&(BackendId, PathBuf)>,
        operation: OpenSide,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.side.is_none(),
            "Close the existing side pane before opening another"
        );
        anyhow::ensure!(
            width >= ConversationSplit::MIN_WIDTH,
            "Not enough room to split this terminal"
        );
        let client = &mut self.main.client;
        anyhow::ensure!(
            client.control.controller && client.subscription.is_some() && !client.switching,
            "Opening a side pane requires the current controller"
        );
        anyhow::ensure!(
            client.config.agents.contains(client.backend),
            "This agent is disabled in config.toml [agents]"
        );
        let choose = matches!(operation, OpenSide::ChooseFork);
        anyhow::ensure!(
            if matches!(operation, OpenSide::New) {
                client.backend == BackendId::Pi
            } else {
                client.backend != BackendId::Dsh || client.binding.is_some()
            },
            "This side operation is not available for the current backend"
        );
        let route = match client
            .selection
            .as_ref()
            .filter(|selection| client.binding.is_none() && selection.backend == BackendId::Pi)
        {
            Some(selection) => match &selection.target {
                ModelRouteTarget::Exact(model) => Some(model.clone()),
                ModelRouteTarget::BackendDefault => None,
            },
            None => client.route.clone(),
        };
        let target = AttachTarget::NewPi {
            project_approval: None,
            cwd: Some(client.cwd.clone()),
            executable: executable
                .filter(|(backend, _)| *backend == BackendId::Pi)
                .map(|(_, path)| path.clone()),
            route: route.clone(),
        };
        let side = Client::detached(
            ConversationId::random()?,
            endpoint.state_dir().to_owned(),
            client.backend,
            client.cwd.clone(),
            route,
            client.config.clone(),
            client.themes.clone(),
        );
        let opening_owner = (!matches!(operation, OpenSide::New)).then(|| {
            (
                client.conversation.clone(),
                client.control.generation,
                client.binding,
            )
        });
        let opening: Attaching<'a> = if matches!(operation, OpenSide::New) {
            Box::pin(attach(endpoint, target))
        } else {
            anyhow::ensure!(
                client.pending.is_none(),
                "Wait for e-server to acknowledge the previous request"
            );
            let (send, receive) = tokio::sync::oneshot::channel();
            match operation {
                OpenSide::Branch(point) => {
                    client.branch_reply = Some(send);
                    client.request(Some(Action::Branch { point }), None).await?;
                }
                OpenSide::ChooseFork => {
                    client.branch_choices = None;
                    client.choosing_branch = true;
                    client.request(Some(Action::BranchChoices), None).await?;
                    self.fork_chooser = Some(ForkChooser {
                        owner: client.conversation.clone(),
                        choices: Vec::new(),
                        selected: 0,
                        reply: send,
                    });
                }
                OpenSide::New => unreachable!(),
            }
            Box::pin(async move {
                let result = receive
                    .await
                    .context("The source disconnected before reporting the branch result")??;
                let mut attachment = attach(
                    endpoint,
                    AttachTarget::Existing {
                        conversation: result.conversation.clone(),
                        cursor: None,
                    },
                )
                .await?;
                attachment.branch = Some(result);
                Ok(attachment)
            })
        };
        let percent = e_tui::config::PaneWidthPercent::from_basis_points(
            e_tui::config::PaneWidthPercent::MAX_BASIS_POINTS,
        )
        .unwrap();
        {
            let mut state = side.state.lock().unwrap();
            state.side_session_opening = true;
            state.parallel_preview_width = Some(percent);
        }
        {
            let mut source = client.state.lock().unwrap();
            self.preview_fullscreen = source.preview.fullscreen;
            source.preview.fullscreen = false;
            source.parallel_preview_width = Some(percent);
        }
        let mut side = Pane::new(side);
        side.opening = Some(opening);
        side.opening_owner = opening_owner;
        side.probe(endpoint, executable.cloned());
        self.side = Some(side);
        self.focus_side = !choose;
        Ok(())
    }
}

impl Pane<'_> {
    fn render(
        &mut self,
        frame: &mut ratatui::Frame,
        focused: bool,
    ) -> Option<e_tui::ui::RenderOutput> {
        let client = &self.client;
        let mut state = client.state.lock().unwrap();
        if state
            .viewport
            .is_some_and(|view| view.main.is_none() && view.preview.is_none())
        {
            return None;
        }
        let mut interaction = std::mem::take(&mut state.interaction);
        let mcp = if focused { None } else { state.mcp.take() };
        let mut queue = queue_projection(&client.queued);
        queue.extend_from_slice(interaction.queue.entries());
        let output = e_tui::ui::render_with_cursor_and_selection(
            frame,
            &mut state,
            &interaction.input,
            &mut interaction.scroll,
            &client.theme,
            RenderOverlays {
                help_visible: focused && interaction.help_visible,
                help_scroll: Some(&mut interaction.help_scroll),
                toast: interaction
                    .notice
                    .visible_text(client.config.copy_toast_secs, Instant::now()),
                input_page: interaction.input_page.as_mut(),
                settings: None,
                approval: interaction
                    .approval
                    .as_ref()
                    .filter(|card| focused || card.review.is_none()),
                queue: &queue,
                pane_resize: if focused {
                    interaction.pane_resize
                } else {
                    Default::default()
                },
            },
            &interaction.mouse_selection,
            &self.presentation,
        );
        if interaction.mouse_selection.is_dragging() {
            e_tui::ui::suppress_graphics(frame.area());
        }
        state.interaction = interaction;
        if mcp.is_some() {
            state.mcp = mcp;
        }
        Some(output)
    }

    fn commit_frame(&mut self, output: Presentation, unobscured: bool) {
        let mut state = self.client.state.lock().unwrap();
        let visible_content = self.first_content.is_some()
            && unobscured
            && state.viewport.is_none_or(|view| view.main.is_some())
            && state.interaction.scroll.follow
            && !state.interaction.help_visible
            && state.interaction.input_page.is_none()
            && state.interaction.approval.is_none()
            && state.reading.is_none()
            && state.mcp.is_none();
        self.presentation
            .commit(output, &mut state.interaction.mouse_selection);
        let work = self
            .client
            .diagnostics
            .enabled()
            .then(|| state.render.transcript_cache.take_work_stats());
        drop(state);
        if let Some(work) = work {
            timing::count(Work::LayoutReuse, work.layout_reuses as usize);
            timing::count(Work::LayoutRebuild, work.rebuilds as usize);
            timing::count(Work::LayoutPatch, work.patches as usize);
            timing::count(Work::MaterializedRow, work.materialized_rows as usize);
        }
        if let Some(span) = self.first_content.take_if(|_| visible_content) {
            span.finish(true);
        }
    }
}

fn pointer(event: &Event) -> Option<PointerEvent> {
    let Event::Mouse(mouse) = event else {
        return matches!(event, Event::FocusLost).then_some(PointerEvent::FocusLost);
    };
    let (column, row) = (mouse.column, mouse.row);
    Some(match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => PointerEvent::PrimaryPress { column, row },
        MouseEventKind::Drag(MouseButton::Left) => PointerEvent::PrimaryDrag { column, row },
        MouseEventKind::Up(MouseButton::Left) => PointerEvent::PrimaryRelease { column, row },
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => PointerEvent::Wheel {
            up: mouse.kind == MouseEventKind::ScrollUp,
            column,
            row,
        },
        _ => return None,
    })
}

pub(super) async fn run(
    main: Client,
    endpoint: &Endpoint,
    phases: &mut PhaseTimers,
    executable: Option<(BackendId, PathBuf)>,
    drafts: &mut Option<Drafts>,
    private_inputs: &mut HashMap<ConversationId, InputState>,
    reporter: Option<&herdr::Reporter>,
) -> anyhow::Result<()> {
    let sync_output = std::env::var("EAGENT_DISABLE_SYNC_OUTPUT").as_deref() != Ok("1");
    #[cfg(windows)]
    let (mut terminal, mut events) = (
        TerminalOwner::new_with_options(
            e_agent::windows_input::enable_virtual_terminal_input,
            sync_output,
        )?,
        ProductionTerminalEvents::new(e_agent::windows_input::native_mods),
    );
    #[cfg(not(windows))]
    let (mut terminal, mut events) = (
        TerminalOwner::new_with_options(|| Ok(()), sync_output)?,
        ProductionTerminalEvents::new(),
    );
    phases.mark("terminal setup");
    if main.config.images_enabled() {
        terminal.negotiate_graphics(&mut events, false).await;
        terminal.enable_transcript_images(crate::transcript_images::load);
    }
    phases.mark("terminal graphics negotiation");
    e_tui::syntax::warm_up();
    phases.mark("syntax warm-up");
    let mut workspace = Workspace {
        main: Pane::new(main),
        side: None,
        focus_side: false,
        split: Default::default(),
        confirming: false,
        preview_fullscreen: false,
        fork_chooser: None,
    };
    let result = drive(
        &mut workspace,
        &mut terminal,
        &mut events,
        endpoint,
        phases,
        executable,
        drafts,
        private_inputs,
        reporter,
    )
    .await;
    let restore = terminal.restore();
    let checkpoint = workspace.main.detach(drafts.as_mut()).await;
    let side_checkpoint = match workspace.side {
        Some(side) => side.detach(drafts.as_mut()).await,
        None => Ok(()),
    };
    result
        .and(restore.map_err(Into::into))
        .and(checkpoint)
        .and(side_checkpoint)
}

#[allow(clippy::too_many_arguments)]
async fn drive<'a>(
    workspace: &mut Workspace<'a>,
    terminal: &mut TerminalOwner,
    events: &mut ProductionTerminalEvents,
    endpoint: &'a Endpoint,
    phases: &mut PhaseTimers,
    executable: Option<(BackendId, PathBuf)>,
    drafts: &mut Option<Drafts>,
    private_inputs: &mut HashMap<ConversationId, InputState>,
    reporter: Option<&herdr::Reporter>,
) -> anyhow::Result<()> {
    let mut scheduler = FrameScheduler::new(Instant::now());
    let mut first_draw = true;
    let mut checkpoint_at = drafts
        .as_ref()
        .map(|_| Instant::now() + CHECKPOINT_INTERVAL);
    loop {
        let now = Instant::now();
        let split = workspace.side.is_some();
        workspace.main.refresh(endpoint, split);
        workspace.main.flush_startup_queue().await?;
        if let Some(side) = &mut workspace.side {
            side.refresh(endpoint, true);
            side.flush_startup_queue().await?;
        }
        Workspace::check_opening_owner(&mut workspace.main, workspace.side.as_ref());
        if let Some(side) = &mut workspace.side {
            Workspace::check_opening_owner(side, Some(&workspace.main));
        }
        if workspace.main.opening_owner.is_none()
            && workspace
                .side
                .as_ref()
                .is_none_or(|side| side.opening_owner.is_none())
        {
            workspace.fork_chooser.take();
        }
        workspace.refresh_fork_chooser();
        let focused = workspace.focused();
        if terminal.set_herdr_fallback_cell_aspect(focused.client.config.herdr_fallback_cell_aspect)
        {
            scheduler.request(DirtyReason::Content, now);
        }
        if let Some(reporter) = reporter {
            reporter.report(focused.client.herdr_status());
        }
        RuntimeController::reconcile_presentation(
            &focused.client.state,
            &focused.presentation,
            &mut scheduler,
            now,
        );
        if scheduler.take_due(now).is_some() {
            workspace.draw(terminal)?;
            scheduler.complete(Instant::now());
            if terminal.images_deferred() {
                scheduler.request(DirtyReason::Content, Instant::now());
            }
            if std::mem::take(&mut first_draw) {
                phases.mark("first draw and submit");
                e_tui::syntax::start_gpu_worker();
                workspace.main.probe(endpoint, executable.clone());
            }
        }
        let deadline = [
            workspace.main.presentation_deadline(now),
            workspace
                .side
                .as_mut()
                .and_then(|pane| pane.presentation_deadline(now)),
        ]
        .into_iter()
        .flatten()
        .min();
        tokio::select! {
            update = workspace.main.next() => {
                if workspace.main.apply(update, endpoint, drafts, private_inputs).await? { break; }
            }
            update = async { workspace.side.as_mut().unwrap().next().await }, if split => {
                if workspace.side.as_mut().unwrap().apply(update, endpoint, drafts, private_inputs).await? { break; }
            }
            event = events.next_event() => {
                let Some(event) = event else { break; };
                let event = event.map_err(anyhow::Error::msg)?;
                let size = match &event {
                    Event::Resize(width, height) => {
                        workspace.split.cancel();
                        #[cfg(unix)]
                        terminal.refresh_graphics_cell_pixels(*width, *height);
                        TerminalSize { width: *width, height: *height }
                    }
                    _ => {
                        let size = terminal.size()?;
                        TerminalSize { width: size.width, height: size.height }
                    }
                };
                let area = workspace.layout(Rect::new(0, 0, size.width, size.height));
                if workspace.confirming {
                    if let Event::Key(key) = event {
                        if key.kind == KeyEventKind::Press {
                            workspace.confirming = false;
                            if matches!(key.code, KeyCode::Char('y' | 'Y')) {
                                workspace.close_focused(drafts, private_inputs).await;
                            }
                        }
                    }
                } else if let Some((review, view)) = &mut workspace.focused().client.workspace_trust {
                    if let Some(trust) = view.input(event) {
                        let key = review.key;
                        workspace.focused().client.request(Some(Action::DecideWorkspaceTrust { key, trust }), None).await?;
                    }
                } else if workspace.focused().client.confirming_recovery() {
                    if let Event::Key(key) = event {
                        if key.kind == KeyEventKind::Press && (key.modifiers - KeyModifiers::SHIFT).is_empty() {
                            let proceed = match key.code {
                                KeyCode::Char('y' | 'Y') => Some(true),
                                KeyCode::Char('n' | 'N') | KeyCode::Esc => Some(false),
                                _ => None,
                            };
                            if let Some(proceed) = proceed {
                                workspace.focused().client.confirm_recovery(proceed).await?;
                            }
                        }
                    }
                } else {
                    let closing = workspace.input(event, size, area, endpoint, executable.as_ref(), drafts).await?;
                    if closing {
                        if workspace.side.is_none() { break; }
                        if workspace.request_close() {
                            workspace.close_focused(drafts, private_inputs).await;
                        }
                    }
                }
                if drafts.is_some() {
                    checkpoint_at.get_or_insert_with(|| Instant::now() + CHECKPOINT_INTERVAL);
                }
                scheduler.request(DirtyReason::Interactive, Instant::now());
                continue;
            }
            _ = wait_for_deadline(scheduler.presentation_deadline(deadline)) => {
                let now = Instant::now();
                if workspace.main.animate(now).await? { break; }
                if let Some(side) = &mut workspace.side {
                    if side.animate(now).await? { break; }
                }
                scheduler.request(DirtyReason::Animation, now);
                continue;
            }
            _ = wait_for_deadline(checkpoint_at) => {
                checkpoint_at = None;
                workspace.main.client.try_checkpoint_draft(drafts.as_mut());
                if let Some(pane) = &workspace.side {
                    pane.client.try_checkpoint_draft(drafts.as_mut());
                }
            }
            _ = wait_for_deadline(scheduler.deadline()) => continue,
            _ = terminal.wait_for_graphics_change() => {},
            _ = e_tui::syntax::gpu_highlights_changed() => {},
        }
        scheduler.request(DirtyReason::Content, Instant::now());
    }
    Ok(())
}

impl<'a> Workspace<'a> {
    #[allow(clippy::too_many_arguments)]
    async fn input(
        &mut self,
        event: Event,
        size: TerminalSize,
        area: Option<Rect>,
        endpoint: &'a Endpoint,
        executable: Option<&(BackendId, PathBuf)>,
        drafts: &mut Option<Drafts>,
    ) -> anyhow::Result<bool> {
        if matches!(event, Event::Key(key) if key.code == KeyCode::Esc && key.kind == KeyEventKind::Press)
        {
            if self.split.is_active() {
                self.split.cancel();
                return Ok(false);
            }
            let state = self.focused().client.state.lock().unwrap();
            if state.side_session_opening
                && state.interaction.input.buf.is_empty()
                && state.interaction.input_page.is_none()
                && !state.interaction.help_visible
            {
                return Ok(true);
            }
        }
        let hit = if let Some(pointer) = pointer(&event) {
            if self.split.handle_pointer(pointer, area) {
                return Ok(false);
            }
            let selecting = self
                .focused()
                .client
                .state
                .lock()
                .unwrap()
                .interaction
                .mouse_selection
                .is_dragging();
            let hit = |column, row| {
                self.side.as_ref().and_then(|pane| {
                    pane.client
                        .state
                        .lock()
                        .unwrap()
                        .viewport
                        .map(|view| view.contains(column, row))
                })
            };
            if !selecting {
                match pointer {
                    PointerEvent::PrimaryPress { column, row }
                        if area.is_some_and(|area| area.contains((column, row).into())) =>
                    {
                        if let Some(side) = hit(column, row) {
                            self.focus_side = side;
                        }
                        None
                    }
                    PointerEvent::Wheel { column, row, .. }
                        if area.is_some_and(|area| area.contains((column, row).into())) =>
                    {
                        hit(column, row)
                    }
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };
        let target_side = hit.unwrap_or(self.focus_side);
        let (target, sibling) = if target_side {
            (
                self.side.as_mut().unwrap(),
                Some(&self.main.client.conversation),
            )
        } else {
            (
                &mut self.main,
                self.side.as_ref().map(|side| &side.client.conversation),
            )
        };
        if Self::fork_key(&mut self.fork_chooser, &mut target.client, &event).await? {
            return Ok(false);
        }
        let prior_draft = target.opening.is_some().then(|| {
            target
                .client
                .state
                .lock()
                .unwrap()
                .interaction
                .input
                .buf
                .clone()
        });
        let closing = target
            .client
            .terminal(
                event,
                size,
                &target.presentation,
                endpoint.state_dir(),
                drafts.as_mut(),
            )
            .await?;
        if closing {
            return Ok(true);
        }
        if let Some(prior_draft) = prior_draft {
            target.draft_touched |=
                target.client.state.lock().unwrap().interaction.input.buf != prior_draft;
        }
        target.navigate(endpoint, executable, sibling).await;
        let command = target
            .client
            .state
            .lock()
            .unwrap()
            .side_commands
            .pop_front();
        use e_tui::runtime::sessions::SideSessionKind;
        match command {
            Some(SideSessionCommand::Toggle) if self.side.is_some() => {
                self.focus_side = !self.focus_side
            }
            Some(SideSessionCommand::Swap) if self.side.is_some() => {
                std::mem::swap(&mut self.main, self.side.as_mut().unwrap());
                self.focus_side = !self.focus_side;
            }
            Some(SideSessionCommand::Close) if self.side.is_some() => return Ok(true),
            Some(SideSessionCommand::Close | SideSessionCommand::Swap) => {
                self.main.client.error("No side pane is open")
            }
            Some(command) => {
                let operation = match command {
                    SideSessionCommand::Create(SideSessionKind::New) => OpenSide::New,
                    SideSessionCommand::Create(SideSessionKind::Clone) => {
                        OpenSide::Branch(BranchPoint::SettledHead)
                    }
                    SideSessionCommand::Create(SideSessionKind::Fork) => OpenSide::ChooseFork,
                    _ => OpenSide::Branch(BranchPoint::BeforeLatestUser),
                };
                if let Err(error) = self
                    .open_side(endpoint, size.width, executable, operation)
                    .await
                {
                    self.focused().client.error(error.to_string());
                }
            }
            None => {}
        }
        Ok(false)
    }
}
