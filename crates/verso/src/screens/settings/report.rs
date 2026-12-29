//! Reports from Help, the Top Drawer and Home. The sheet owns the one
//! active upload, so closing it cancels the job and discards late replies.
use crate::app_store::Store;
use crate::gfx::HAlign;
use crate::i18n::L10n;
use crate::report::upload::{SendError, Sending};
use crate::ui::gesture::Gesture;
use crate::ui::theme::{INK2, Theme};
use crate::ui::widget::DrawCx;
use crate::ui::widgets::{Button, ButtonKind, Sheet};
use verso_core::device::Waker;
use verso_core::geom::Rect;

pub(crate) enum ReportClose {
    Secondary,
    Back,
}

pub(crate) struct ReportSheet {
    sheet: Sheet,
    filename: String,
    message: String,
    body: Rect,
    status: Rect,
    error: Option<SendError>,
    send: Button,
    close: Button,
    sending: Option<Sending>,
    l10n: L10n,
}

fn error_id(error: SendError) -> &'static str {
    match error {
        SendError::Offline => "report-send-offline",
        SendError::RedactionUnavailable => "report-send-private",
        SendError::Failed => "report-send-failed",
    }
}

impl ReportSheet {
    pub(crate) fn new(t: &Theme, screen: Rect, filename: String, l10n: L10n) -> Self {
        Self::open(t, screen, filename, l10n, "report-sheet-title", "common-close")
    }

    pub(crate) fn crash(t: &Theme, screen: Rect, filename: String, l10n: L10n) -> Self {
        Self::open(t, screen, filename, l10n, "home-crash-title", "home-crash-dismiss")
    }

    fn open(t: &Theme, screen: Rect, filename: String, l10n: L10n, title: &str, secondary: &str) -> Self {
        let sheet = Sheet::open(l10n.t(title), t.mm(68.0).min(screen.h), screen, t);
        let c = sheet.content(t);
        let mut close = Button::new(l10n.t(secondary), ButtonKind::Secondary);
        let mut send = Button::new(l10n.t("report-send"), ButtonKind::Primary);
        let w = (c.w - t.margin) / 2;
        let y = c.bottom() - t.margin - t.button_h;
        close.place(Rect::new(c.x, y, w, t.button_h), t);
        send.place(Rect::new(c.right() - w, y, w, t.button_h), t);
        let status = Rect::new(c.x, y - t.mm(8.0), c.w, t.mm(7.0));
        let body = Rect { h: status.y - c.y, ..c };
        let message = l10n.fmt("report-sheet-details", &[("path", crate::report::shown_path(&filename).into())]);
        Self { sheet, filename, message, body, status, error: None, send, close, sending: None, l10n }
    }

    pub(crate) fn draw(&self, cx: &mut DrawCx) {
        self.sheet.draw(cx);
        cx.paragraph(&self.message, cx.theme.small.gray(INK2), self.body, HAlign::Left);
        if let Some(error) = self.error {
            cx.paragraph(&self.l10n.t(error_id(error)), cx.theme.small, self.status, HAlign::Center);
        }
        self.close.draw(cx);
        self.send.draw(cx);
    }

    pub(crate) fn on_gesture(&mut self, g: &Gesture, store: &Store, waker: &Waker) -> Option<ReportClose> {
        if self.send.on_gesture(g) {
            self.set_sending(Some(Sending::start(store, self.filename.clone(), waker.clone())));
        }
        if self.sheet.on_gesture(g) {
            Some(ReportClose::Back)
        } else {
            self.close.on_gesture(g).then_some(ReportClose::Secondary)
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.sending.is_some()
    }

    #[cfg(test)]
    pub(crate) fn simulate_send(&mut self, result: Result<(), SendError>) {
        self.set_sending(Some(Sending::done(result)));
        assert!(!self.send.enabled);
        assert_eq!(self.send.label, "Sending…");
    }

    #[cfg(test)]
    pub(crate) fn assert_ready(&self, error: Option<SendError>) {
        assert_eq!(self.error, error);
        assert!(self.send.enabled);
        assert_eq!(self.send.label, "Send report");
    }

    fn set_sending(&mut self, job: Option<Sending>) {
        self.error = None;
        self.send.enabled = job.is_none();
        self.send.label = self.l10n.t(if job.is_some() { "report-sending" } else { "report-send" }).into_owned();
        self.sending = job;
    }

    pub(crate) fn on_sleep(&mut self) {
        if self.busy() {
            self.set_sending(None);
        }
    }

    /// None while idle or waiting, true to close on success.
    pub(crate) fn poll(&mut self) -> Option<bool> {
        let result = self.sending.as_ref()?.finished()?;
        self.set_sending(None);
        self.error = result.err();
        Some(self.error.is_none())
    }
}

#[cfg(test)]
pub(super) fn fit_samples(
    t: &Theme,
    screen: Rect,
    text: &mut crate::gfx::TextRenderer,
    l10n: L10n,
) -> Vec<crate::ui::fit::Parts> {
    let report = ReportSheet::new(t, screen, "report-20261122-123000_99.txt".into(), l10n);
    report.fit_samples("ReportSheet", t, text)
}

#[cfg(test)]
impl ReportSheet {
    pub(crate) fn secondary_rect(&self) -> Rect {
        self.close.rect()
    }

    pub(crate) fn fit_samples(
        &self,
        name: &'static str,
        t: &Theme,
        text: &mut crate::gfx::TextRenderer,
    ) -> Vec<crate::ui::fit::Parts> {
        use crate::ui::fit::{Parts, text_h};
        [SendError::Offline, SendError::RedactionUnavailable, SendError::Failed]
            .into_iter()
            .map(|error| {
                Parts::new(name, self.sheet.rect(), [self.close.rect(), self.send.rect()])
                    .body(self.body, text_h(text, &self.message, t.small, self.body.w))
                    .body(self.status, text_h(text, &self.l10n.t(error_id(error)), t.small, self.status.w))
            })
            .collect()
    }
}
