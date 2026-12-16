//! A microphone always belongs to one visible draft and one authenticated
//! connection. Reconnection, a tab change or loss of focus ends the session.
use super::*;
use crate::speech::{
    device::{Command as AudioCommand, Devices, Event as AudioEvent},
    pcm::{FORMAT, Playback},
};
use gpui::Div;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Dictation,
    Call,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    Opening,
    Listening,
    Stopping,
    Transcribing,
}

pub(in crate::ui) struct Speech {
    id: Uuid,
    key: String,
    mode: Mode,
    phase: Phase,
    device: Option<Devices>,
    started: Instant,
    last_update: Instant,
    sequence: u32,
    acknowledged: i64,
    muted: bool,
    partial: String,
    playing: usize,
    #[cfg(all(unix, feature = "ui-smoke"))]
    played: usize,
}

impl Speech {
    fn new(key: String, mode: Mode) -> Self {
        Self {
            id: Uuid::new_v4(),
            key,
            mode,
            phase: Phase::Connecting,
            device: None,
            started: Instant::now(),
            last_update: Instant::now(),
            sequence: 0,
            acknowledged: -1,
            muted: false,
            partial: String::new(),
            playing: 0,
            #[cfg(all(unix, feature = "ui-smoke"))]
            played: 0,
        }
    }
    fn command(&self, cmd: AudioCommand) -> Result<(), String> {
        self.device
            .as_ref()
            .ok_or("Audio device is unavailable.")?
            .send(cmd)
            .map_err(|e| e.to_string())
    }

    fn state(&self) -> String {
        match self.phase {
            Phase::Connecting => "Connecting to host…".into(),
            Phase::Opening => "Starting microphone…".into(),
            Phase::Stopping => "Stopping microphone…".into(),
            Phase::Transcribing => "Transcribing…".into(),
            Phase::Listening => {
                let time = self.started.elapsed().as_secs();
                let state = if self.playing > 0 {
                    "Playing reply"
                } else if self.muted {
                    "Muted"
                } else if self.mode == Mode::Call {
                    "Voice call"
                } else {
                    "Dictating"
                };
                format!("{state}  {}:{:02}", time / 60, time % 60)
            }
        }
    }
}

impl Desktop {
    fn voice_available(&self, mode: Mode) -> bool {
        if self.scope() != Scope::Owner {
            return false;
        }
        let Some(server) = &self.connection.server else {
            return false;
        };
        match mode {
            Mode::Dictation => [
                "dictation.stream.start",
                "dictation.stream.chunk",
                "dictation.stream.finish",
                "dictation.stream.cancel",
            ]
            .iter()
            .all(|m| server.supports_event(m)),
            Mode::Call => {
                self.agent().is_some_and(|a| a.writable() && !a.running())
                    && server.supports("voice.mode.set")
                    && server.supports_event("voice.audio.chunk")
                    && server.supports_event("voice.audio.played")
            }
        }
    }
    pub(super) fn show_voice_button(&self) -> bool {
        self.speech.is_none()
            && (self.voice_available(Mode::Dictation) || self.voice_available(Mode::Call))
    }

    pub(super) fn microphone(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut choices = Vec::new();
        if self.voice_available(Mode::Dictation) {
            choices.push(Choice::new(
                "mic",
                "Dictate into draft",
                "The host transcribes your audio. Review the text before sending.",
                |s, w, cx| s.speech_consent(Mode::Dictation, w, cx),
            ));
        }
        if self.voice_available(Mode::Call) {
            choices.push(Choice::new(
                "phone",
                "Voice conversation",
                "Talk directly to this agent and hear spoken replies.",
                |s, w, cx| s.speech_consent(Mode::Call, w, cx),
            ));
        }
        self.picker(tr("Microphone"), choices, w, cx);
    }

    fn speech_consent(&mut self, mode: Mode, window: &mut Window, cx: &mut Cx) {
        let (title, submit, effect) = match mode {
            Mode::Dictation => (
                "Dictate into draft?",
                tr("Start dictation"),
                "Press Done to append the transcript to this draft. Recording stops after five minutes.",
            ),
            Mode::Call => (
                "Start a voice conversation?",
                "Start call",
                "The agent can act on spoken instructions. Your microphone pauses during replies.",
            ),
        };
        let host = self.host_id().to_owned();
        let key = self.draft_key.clone();
        let body = format!(
            "Microphone audio will stream to {} and may be processed by its speech provider. Charges may apply. Switching tabs or windows stops the microphone.\n\n{effect}",
            self.connection.host()
        );
        self.form(
            title,
            body,
            submit,
            Vec::new(),
            window,
            cx,
            move |s, _, w, _| {
                if !w.is_window_active()
                    || s.host_id() != host
                    || s.draft_key != key
                    || s.page != Page::Workspace
                {
                    return Err("Return to the original conversation and try again.".into());
                }
                s.start_speech(mode)
            },
        );
    }

    fn start_speech(&mut self, mode: Mode) -> Result<(), String> {
        if !self.voice_available(mode)
            || self.speech.is_some()
            || self.drafts.get(&self.draft_key).is_some_and(|d| d.sending)
        {
            return Err("This conversation is not ready for speech.".into());
        }
        let state = Speech::new(self.draft_key.clone(), mode);
        let id = state.id;
        match mode {
            Mode::Call => {
                let agent = self
                    .agent_id()
                    .ok_or("Choose an agent before starting a call.")?
                    .to_owned();
                let params = json!({"enabled":true, "agentId":agent});
                if !self.request("voice.mode.set", params, move |s, reply, w, cx| {
                    if !s.speech.as_ref().is_some_and(|v| v.id == id) {
                        return;
                    }
                    match checked(reply) {
                        Ok(data) if data["enabled"] == true && data["agentId"] == agent => {
                            s.start_device(w, cx)
                        }
                        Ok(_) => s.speech_error("Voice was not enabled for the selected agent."),
                        Err(error) => s.speech_error(error),
                    }
                }) {
                    return Err("Could not connect to this agent.".into());
                }
            }
            Mode::Dictation => self.signal(
                "dictation.stream.start",
                json!({"dictationId":id.to_string(),"format":FORMAT}),
            )?,
        }
        self.speech = Some(state);
        Ok(())
    }

    fn signal(&self, method: &'static str, params: Value) -> Result<(), String> {
        if !self.scope().allows(method) {
            return Err("Unavailable on this share.".into());
        }
        self.connection
            .client
            .as_ref()
            .ok_or("The host disconnected.")?
            .signal(method, params)
            .map_err(|e| e.to_string())
    }

    fn start_device(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(state) = &mut self.speech else {
            return;
        };
        if state.phase != Phase::Connecting || !w.is_window_active() || state.key != self.draft_key
        {
            self.stop_speech();
            return;
        }
        state.phase = Phase::Opening;
        let id = state.id;
        #[cfg(feature = "ui-smoke")]
        let simulated = self.services.ephemeral;
        #[cfg(not(feature = "ui-smoke"))]
        let simulated = false;
        let events = match Devices::open(state.mode == Mode::Call, simulated) {
            Ok((device, events)) => {
                state.device = Some(device);
                events
            }
            Err(e) => return self.speech_error(e.to_string()),
        };
        cx.spawn_in(w, async move |view, cx| {
            loop {
                let event = events.recv().await.ok();
                let done = matches!(
                    event,
                    None | Some(AudioEvent::Finished | AudioEvent::Error(_))
                );
                let active = view.update_in(cx, |s, w, cx| {
                    if !s.speech.as_ref().is_some_and(|v| v.id == id) {
                        return false;
                    }
                    if !w.is_window_active() {
                        s.stop_speech();
                    } else if let Err(error) = s.device_event(event) {
                        s.speech_error(error);
                    }
                    if done || !matches!(s.speech.as_ref().map(|s| s.phase), Some(Phase::Listening))
                    {
                        cx.notify();
                    }
                    s.speech.is_some()
                });
                if done || !active.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn device_event(&mut self, event: Option<AudioEvent>) -> Result<(), String> {
        let Some(state) = &mut self.speech else {
            return Ok(());
        };
        let id = state.id.to_string();
        match event {
            Some(AudioEvent::Ready) => {
                state.phase = Phase::Listening;
                state.started = Instant::now();
            }
            Some(AudioEvent::Audio(audio)) => {
                if state.muted || state.key != self.draft_key {
                    return Ok(());
                }
                match state.mode {
                    Mode::Dictation => {
                        let seq = state.sequence;
                        if i64::from(seq) - state.acknowledged > 64 {
                            return Err(
                                "The host fell behind during dictation. Please reconnect.".into()
                            );
                        }
                        state.sequence += 1;
                        self.signal(
                            "dictation.stream.chunk",
                            json!({"dictationId":id,"seq":seq,"format":FORMAT,"audio":audio}),
                        )?;
                    }
                    Mode::Call => self.signal(
                        "voice.audio.chunk",
                        json!({"format":FORMAT,"audio":audio,"isLast":false}),
                    )?,
                }
            }
            Some(AudioEvent::Played(chunk)) => {
                state.playing = state.playing.saturating_sub(1);
                #[cfg(all(unix, feature = "ui-smoke"))]
                {
                    state.played += 1;
                }
                self.signal("voice.audio.played", json!({"id":chunk}))?;
            }
            Some(AudioEvent::Finished) => {
                state.device = None;
                state.phase = Phase::Transcribing;
                state.last_update = Instant::now();
                let last = state
                    .sequence
                    .checked_sub(1)
                    .ok_or("No audio was recorded.")?;
                self.signal(
                    "dictation.stream.finish",
                    json!({"dictationId":id,"finalSeq":last}),
                )?;
            }
            Some(AudioEvent::Error(message)) => return Err(message),
            None => return Err("The audio device closed unexpectedly.".into()),
        }
        Ok(())
    }

    pub(in crate::ui) fn stop_speech(&mut self) {
        let Some(mut state) = self.speech.take() else {
            return;
        };
        state.device = None;
        if !self.connection.online() {
            return;
        }
        match state.mode {
            Mode::Dictation => {
                let _ = self.signal(
                    "dictation.stream.cancel",
                    json!({"dictationId":state.id.to_string()}),
                );
            }
            Mode::Call => {
                self.request("voice.mode.set", json!({"enabled":false}), |_, _, _, _| {});
            }
        }
    }

    fn speech_error(&mut self, message: impl Into<String>) {
        self.stop_speech();
        self.fail(message);
    }

    fn finish_dictation(&mut self) {
        if let Some(state) = &mut self.speech
            && state.mode == Mode::Dictation
            && state.phase == Phase::Listening
        {
            state.phase = Phase::Stopping;
            state.last_update = Instant::now();
            if let Err(error) = state.command(AudioCommand::Finish) {
                self.speech_error(error);
            }
        }
    }

    fn mute_call(&mut self, _: &mut Window, _: &mut Cx) {
        if let Some(state) = &mut self.speech
            && state.mode == Mode::Call
        {
            state.muted = !state.muted;
            if let Err(error) = state.command(AudioCommand::Mute(state.muted)) {
                self.speech_error(error);
            }
        }
    }

    pub(in crate::ui) fn speech_tick(&mut self, w: &Window, cx: &mut Cx) {
        let Some(state) = &self.speech else {
            return;
        };
        if !w.is_window_active()
            || self.modal.is_some()
            || state.key != self.draft_key
            || self.page != Page::Workspace
        {
            self.stop_speech();
        } else if state.phase == Phase::Listening {
            if state.mode == Mode::Dictation && state.started.elapsed().as_secs() >= 300 {
                self.finish_dictation();
            }
        } else if state.last_update.elapsed().as_secs()
            > if state.phase == Phase::Transcribing {
                125
            } else {
                45
            }
        {
            self.speech_error("The audio session timed out.");
        }
        cx.notify();
    }

    pub(in crate::ui) fn speech_event(
        &mut self,
        method: &str,
        data: &Value,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(state) = &mut self.speech else {
            return;
        };
        if state.key != self.draft_key || !w.is_window_active() {
            self.stop_speech();
            return;
        }
        match state.mode {
            Mode::Dictation if data["dictationId"] == state.id.to_string() => match method {
                "dictation.stream.ack" => {
                    let Some(seq) = data["ackSeq"].as_i64() else {
                        return;
                    };
                    if seq >= i64::from(state.sequence) || seq < -1 {
                        self.speech_error("Invalid dictation acknowledgment.");
                        return;
                    }
                    state.acknowledged = state.acknowledged.max(seq);
                    if state.phase == Phase::Connecting && seq == -1 {
                        self.start_device(w, cx);
                    }
                }
                "dictation.stream.error" => self.speech_error(text(data, "error")),
                "dictation.stream.partial" => state.partial = label(&text(data, "text"), 140),
                "dictation.stream.final" if state.phase == Phase::Transcribing => {
                    self.stop_speech();
                    let transcript = text(data, "text");
                    if transcript.trim().is_empty() {
                        self.fail("The host did not detect any words.");
                        return;
                    }
                    let mut draft = self.composer.read(cx).value().to_string();
                    if !draft.is_empty() && !draft.ends_with(char::is_whitespace) {
                        draft.push(' ');
                    }
                    draft.push_str(transcript.trim());
                    self.fill_composer(draft, w, cx);
                }
                _ => {}
            },
            Mode::Call => match method {
                "voice.session.closed" => {
                    self.speech = None;
                    self.success("Call ended");
                }
                "voice.error" => self.speech_error(text(data, "error")),
                "voice.input.state" if data["isSpeaking"] == true && state.device.is_some() => {
                    state.playing = 0;
                    if let Err(error) = state.command(AudioCommand::Clear) {
                        self.speech_error(error);
                    }
                }
                "voice.transcription.result" => state.partial = label(&text(data, "text"), 140),
                "voice.audio.output" if state.device.is_some() => {
                    let Some(block) = Playback::parse(data) else {
                        return self.speech_error("The host returned unsupported audio.");
                    };
                    state.playing += 1;
                    if let Err(error) = state.command(AudioCommand::Play(block)) {
                        self.speech_error(error);
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    pub(super) fn speech_controls(&self, p: Palette, cx: &mut Cx) -> Option<Div> {
        let state = self.speech.as_ref()?;
        let call = state.mode == Mode::Call;
        let recording = state.phase == Phase::Listening;
        let active = recording && !state.muted && state.playing == 0;
        let status = row()
            .gap(px(7.))
            .w_full()
            .child(dot(if active { p.danger } else { p.sub }))
            .child(
                line(state.state())
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(spacer())
            .when(call && recording, |s| {
                s.child(tool(
                    "speech-mute",
                    if state.muted { "mic" } else { "mic-off" },
                    if state.muted { "Unmute" } else { "Mute" },
                    cx,
                    Self::mute_call,
                ))
            })
            .when(!call && recording, |s| {
                s.child(button("speech-finish", tr("Done"), cx, |s, _, _| {
                    s.finish_dictation()
                }))
            })
            .child(
                button(
                    "speech-stop",
                    if call { "End call" } else { tr("Cancel") },
                    cx,
                    |s, _, _| s.stop_speech(),
                )
                .text_color(p.danger),
            );
        Some(
            col()
                .gap(px(4.))
                .w_full()
                .p(px(7.))
                .rounded(px(8.))
                .bg(p.sidebar)
                .child(status)
                .when(!state.partial.is_empty(), |s| {
                    s.child(muted(p, state.partial.clone()))
                }),
        )
    }

    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn recorded(&self, call: bool) -> bool {
        self.speech.as_ref().is_some_and(|s| {
            s.phase == Phase::Listening
                && if call {
                    s.mode == Mode::Call && s.played == 2 && s.partial == "dictated text"
                } else {
                    s.mode == Mode::Dictation && s.acknowledged >= 0
                }
        })
    }
}
