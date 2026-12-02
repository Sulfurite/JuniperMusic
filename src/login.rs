use crate::{
    core::AuthStage,
    engine::Command,
    skin::{self, Icon, Palette},
};
use eframe::egui::{self, Context, Frame, Id, Margin, RichText, TextEdit, vec2};
use zeroize::Zeroizing;

#[derive(Default)]
pub struct Login {
    visible: bool,
    stage: Option<AuthStage>,
    error: Option<&'static str>,
    username: Zeroizing<String>,
    password: Zeroizing<String>,
    code: Zeroizing<String>,
    focus: bool,
}

impl Login {
    pub fn start(&mut self) {
        *self = Self {
            visible: true,
            ..Self::default()
        };
    }

    pub fn stage(&mut self, stage: AuthStage) {
        if self.visible {
            self.focus = matches!(stage, AuthStage::Credentials | AuthStage::Code)
                && self.stage != Some(stage);
            self.stage = Some(stage);
        }
    }

    pub fn finish(&mut self, result: Result<(), &'static str>) {
        if self.visible {
            match result {
                Ok(()) => *self = Self::default(),
                Err(error) => self.error = Some(error),
            }
        }
    }

    pub fn is_open(&self) -> bool {
        self.visible
    }

    pub fn show(&mut self, context: &Context, colors: Palette) -> Option<Command> {
        if !self.visible {
            return None;
        }
        let password_id = Id::new("juniper-password");
        let code_id = Id::new("juniper-code");
        let username_id = Id::new("juniper-account");
        let modal = egui::Modal::new(Id::new("juniper-login"))
            .frame(
                Frame::new()
                    .fill(colors.rail)
                    .corner_radius(13)
                    .inner_margin(Margin::same(24))
                    .stroke(egui::Stroke::new(1.0_f32, colors.line)),
            )
            .show(context, |ui| {
                ui.set_width(340.);
                let (icon, _) = ui.allocate_exact_size(vec2(44., 44.), egui::Sense::hover());
                ui.painter().rect_filled(icon, 10, colors.accent);
                Icon::Note.paint(ui, icon.center(), 26., colors.on_accent);
                ui.add_space(9.);
                ui.label(RichText::new("Подключить Apple Music").size(24.).strong());
                ui.add_space(4.);
                if let Some(error) = self.error {
                    ui.label(error);
                    ui.add_space(12.);
                    if ui.button("Попробовать ещё раз").clicked() {
                        self.start();
                        return Some(Command::Authenticate);
                    }
                } else {
                    match self.stage {
                        Some(AuthStage::Credentials) => {
                            ui.label(
                                RichText::new(
                                    "Войдите с аккаунтом Apple, на котором есть подписка.",
                                )
                                .color(colors.dim),
                            );
                            ui.add_space(10.);
                            ui.label("Почта или телефон");
                            let account = skin::field(
                                ui,
                                colors,
                                TextEdit::singleline(&mut *self.username)
                                    .id(username_id)
                                    .char_limit(256),
                                340.,
                                false,
                            );
                            if std::mem::take(&mut self.focus) {
                                account.request_focus();
                            }
                            ui.label("Пароль");
                            let password = skin::field(
                                ui,
                                colors,
                                TextEdit::singleline(&mut *self.password)
                                    .id(password_id)
                                    .password(true)
                                    .char_limit(512),
                                340.,
                                false,
                            );
                            let enter = password.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let valid =
                                !self.username.trim().is_empty() && !self.password.is_empty();
                            ui.add_space(7.);
                            if skin::pill(ui, colors, "Продолжить", None, valid).clicked()
                                || (enter && valid)
                            {
                                self.stage = Some(AuthStage::Working);
                                return Some(Command::AuthCredentials {
                                    username: std::mem::take(&mut self.username),
                                    password: std::mem::take(&mut self.password),
                                });
                            }
                        }
                        Some(AuthStage::Code) => {
                            ui.label(
                                RichText::new("Введите шестизначный код с доверенного устройства.")
                                    .color(colors.dim),
                            );
                            ui.add_space(10.);
                            let code = skin::field(
                                ui,
                                colors,
                                TextEdit::singleline(&mut *self.code)
                                    .id(code_id)
                                    .password(true)
                                    .char_limit(6),
                                340.,
                                false,
                            );
                            if std::mem::take(&mut self.focus) {
                                code.request_focus();
                            }
                            let valid = self.code.len() == 6
                                && self.code.bytes().all(|byte| byte.is_ascii_digit());
                            let enter =
                                code.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if skin::pill(ui, colors, "Подтвердить", None, valid).clicked()
                                || (enter && valid)
                            {
                                self.stage = Some(AuthStage::Working);
                                return Some(Command::AuthCode(std::mem::take(&mut self.code)));
                            }
                        }
                        stage => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(match stage {
                                    Some(AuthStage::Session) => "Сохраняем сессию…",
                                    Some(AuthStage::Verifying) => "Проверяем код…",
                                    _ => "Подключаемся к Apple Music…",
                                });
                            });
                        }
                    }
                }
                ui.add_space(12.);
                ui.label(
                    RichText::new("На этом компьютере останется зашифрованная сессия.")
                        .color(colors.dim)
                        .size(12.),
                );
                ui.add_space(4.);
                ui.button("Отмена").clicked().then_some(Command::AuthCancel)
            });
        let command = if modal.should_close() {
            Some(Command::AuthCancel)
        } else {
            modal.inner
        };
        if command.is_some() {
            for id in [username_id, password_id, code_id] {
                egui::text_edit::TextEditState::default().store(context, id);
            }
        }
        if matches!(command, Some(Command::AuthCancel)) {
            *self = Self::default();
        }
        command
    }
}
