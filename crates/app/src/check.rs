//! The proof: the project's own check, run by the IDE, valid only for the files it ran on.

use std::path::PathBuf;
use std::time::Duration;

use futures::channel::oneshot;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use review::proof::{Proof, Stop, usual_check};

use crate::preferences::Preferences;
use crate::{motion, theme};

pub struct Check {
    root: PathBuf,
    command: Entity<InputState>,
    /// Present while a check runs.
    running: Option<Stop>,
    result: Option<Finished>,
    /// How many checks ran, so each result appears anew.
    runs: usize,
    shows_output: bool,
    looking: Task<()>,
    _subscription: Subscription,
}

struct Finished {
    /// Away while another thread compares the files.
    proof: Option<Proof>,
    passed: bool,
    summary: SharedString,
    output: SharedString,
    /// Whether the files are still the ones it ran on.
    holds: bool,
}

impl Check {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let known = Preferences::read(cx)
            .check(&root)
            .or_else(|| usual_check(&root).map(str::to_string))
            .unwrap_or_default();
        let command = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Comando de teste")
                .default_value(known)
        });
        let _subscription =
            cx.subscribe_in(&command, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.run(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        Self {
            root,
            command,
            running: None,
            result: None,
            runs: 0,
            shows_output: false,
            looking: Task::ready(()),
            _subscription,
        }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = self.command.read(cx).value().trim().to_string();
        if self.running.is_some() || command.is_empty() {
            return;
        }
        let root = self.root.clone();
        Preferences::update(cx, |preferences| preferences.set_check(&root, &command));
        let stop = Stop::default();
        self.running = Some(stop.clone());
        self.shows_output = false;
        cx.notify();

        // A check may take minutes, which would hold up a shared thread.
        let (sender, done) = oneshot::channel();
        std::thread::spawn(move || {
            let result = Proof::run(&root, &command, &stop).map(|mut proof| {
                let holds = proof.holds(&root).unwrap_or(false);
                (proof, holds)
            });
            let _ = sender.send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.running = None;
                match done {
                    Ok(Ok((proof, holds))) => {
                        this.runs += 1;
                        this.shows_output = !proof.passed();
                        this.result = Some(Finished {
                            passed: proof.passed(),
                            summary: summary(&proof, holds).into(),
                            output: proof.output.trim().to_string().into(),
                            holds,
                            proof: Some(proof),
                        });
                    }
                    Ok(Err(error)) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Ok(Err(error)) => {
                        window.push_notification(format!("O teste não rodou: {error}"), cx);
                    }
                    Err(_) => window.push_notification("O teste não rodou.", cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = &self.running {
            stop.stop();
        }
        cx.notify();
    }

    /// Something in the folder may have changed, and with it what the proof is worth.
    pub fn look_again(&mut self, cx: &mut Context<Self>) {
        let Some(finished) = &mut self.result else {
            return;
        };
        let Some(mut proof) = finished.proof.take() else {
            // Already looking; the next change asks again.
            return;
        };
        let root = self.root.clone();
        let timer = cx.background_executor().timer(Duration::from_millis(300));
        let compared = cx.background_spawn(async move {
            timer.await;
            let holds = proof.holds(&root).unwrap_or(false);
            (proof, holds)
        });
        self.looking = cx.spawn(async move |this, cx| {
            let (proof, holds) = compared.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(finished) = &mut this.result {
                    finished.proof = Some(proof);
                    finished.holds = holds;
                    cx.notify();
                }
            });
        });
    }

    /// Whether the check passed on the files as they are.
    pub fn is_proven(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|finished| finished.passed && finished.holds)
    }
}

fn summary(proof: &Proof, holds: bool) -> String {
    let took = format!("{:.1} s", proof.took.as_secs_f32()).replace('.', ",");
    match (proof.passed(), proof.tests) {
        (true, Some(0)) => format!("Passou, mas nenhum teste rodou · {took}"),
        (true, _) if !holds => format!("Passou, mas mudou arquivos do projeto · {took}"),
        (true, Some(1)) => format!("1 teste passou · {took}"),
        (true, Some(tests)) => format!("{tests} testes passaram · {took}"),
        (true, None) => format!("Passou · {took}"),
        (false, _) => match proof.code {
            Some(code) => format!("Falhou com código {code} · {took}"),
            None => format!("Interrompido · {took}"),
        },
    }
}

impl Render for Check {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.command.read(cx).value().trim().is_empty();
        let running = self.running.is_some();
        let button = Button::new("prove").small().outline();
        let button = match running {
            true => button
                .label("Parar")
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            false => button
                .label("Provar")
                .tooltip("Rodar o teste e guardar o resultado para estes arquivos")
                .disabled(empty)
                .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
        };

        let result = self.result.as_ref().filter(|_| !running).map(|finished| {
            // Shape tells the states apart, not color alone.
            let (icon, color, text) = match (finished.passed, finished.holds) {
                (true, true) => (
                    Lucide::CircleCheck,
                    cx.theme().green,
                    finished.summary.clone(),
                ),
                (true, false) => (
                    Lucide::CircleDashed,
                    theme::faint(cx),
                    "Valia antes da última mudança.".into(),
                ),
                (false, _) => (Lucide::CircleX, cx.theme().red, finished.summary.clone()),
            };
            let line = h_flex()
                .gap_2()
                .items_start()
                .text_size(px(12.))
                .child(
                    Icon::new(icon)
                        .with_size(px(14.))
                        .mt(px(2.))
                        .text_color(color),
                )
                .child(div().flex_1().min_w_0().child(text))
                .children((!finished.output.is_empty()).then(|| {
                    Button::new("output")
                        .ghost()
                        .xsmall()
                        .label(match self.shows_output {
                            true => "Fechar",
                            false => "Saída",
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shows_output = !this.shows_output;
                            cx.notify();
                        }))
                }));
            let output = self.shows_output.then(|| {
                let lines: Vec<_> = finished.output.lines().collect();
                let end = lines[lines.len().saturating_sub(200)..].join("\n");
                div()
                    .id("check-output")
                    .max_h(px(180.))
                    .overflow_scroll()
                    .p_2()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(11.))
                    .child(end)
            });
            motion::rise(
                ("check-result", self.runs),
                v_flex().gap_2().child(line).children(output),
            )
        });

        v_flex()
            .flex_shrink_0()
            .gap_2()
            .px_3()
            .pb_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .h(px(36.))
                    .px_1()
                    .child(theme::section("Prova", cx)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.command)
                                .small()
                                .aria_label("Comando de teste")
                                .disabled(running)
                                .font_family(cx.theme().mono_font_family.clone()),
                        ),
                    )
                    .child(button),
            )
            .children(running.then(|| {
                div()
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child("Rodando…")
            }))
            .children(result)
    }
}
