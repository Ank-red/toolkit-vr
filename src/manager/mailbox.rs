//! ワーカースレッド向けの非ブロッキング 1-slot 最新値メールボックス。
//!
//! 無制限 `mpsc` キューに未消費フレームを蓄積させず、スロット別の最新 1 件だけを
//! O(1) で上書き合流（コアレシング）する。旧値はロック外で解放するため、
//! 数 MB の画像バッファを含む `PanelSpec` が高頻度送信されても UI スレッドを塞がない。

use std::collections::VecDeque;
use std::sync::mpsc::Sender;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use crate::error::OverlayError;
use crate::types::{OverlayConfig, PanelSpec};

/// 同時に待機を許可するプレビュー PNG 生成要求の上限件数。
const MAX_PENDING_PREVIEWS: usize = 8;

/// 停止済みエラーを生成する。
pub(super) fn worker_stopped_err() -> OverlayError {
    OverlayError::Manager("オーバーレイスレッドは停止しています".to_string())
}

/// 単一スロットで最新値 1 件のみを保持し、単調増加の世代番号を付与するコンテナ。
#[derive(Debug)]
struct LatestSlot<T> {
    pending: Option<(u64, T)>,
    generation: u64,
    dropped: u64,
}

impl<T> Default for LatestSlot<T> {
    fn default() -> Self {
        Self {
            pending: None,
            generation: 0,
            dropped: 0,
        }
    }
}

impl<T> LatestSlot<T> {
    /// 最新値でスロットを O(1) 上書きし、`(新世代番号, 追い出された旧値)` を返す。
    fn replace(&mut self, value: T) -> (u64, Option<T>) {
        // 0 は初期未適用状態やラップ後の衝突を避けるため 1 始まりで単調増加させる
        let next_gen = self.generation.wrapping_add(1).max(1);
        self.generation = next_gen;
        let evicted = self.pending.replace((next_gen, value)).map(|(_, old)| old);
        if evicted.is_some() {
            self.dropped = self.dropped.saturating_add(1);
        }
        (next_gen, evicted)
    }

    /// 未消費の最新値を取り出す。
    fn take(&mut self) -> Option<(u64, T)> {
        self.pending.take()
    }

    /// 未消費の値を保持しているかを返す。
    #[cfg(test)]
    const fn has_pending(&self) -> bool {
        self.pending.is_some()
    }
}

/// メールボックスの内部共有状態。
#[derive(Default)]
struct MailboxState {
    panel: LatestSlot<PanelSpec>,
    config: LatestSlot<OverlayConfig>,
    switch_peer: LatestSlot<String>,
    previews: VecDeque<Sender<Result<Vec<u8>, OverlayError>>>,
    stop_requested: bool,
    stopped: bool,
}

impl MailboxState {
    fn has_urgent_work(&self) -> bool {
        self.stop_requested || !self.previews.is_empty()
    }

    #[cfg(test)]
    fn has_any_work(&self) -> bool {
        self.has_urgent_work()
            || self.panel.has_pending()
            || self.config.has_pending()
            || self.switch_peer.has_pending()
    }
}

/// ワーカースレッドが 1 回でまとめて回収した最新コマンド群。
#[derive(Default)]
pub(super) struct MailboxBatch {
    /// 最新 1 件のパネル更新 `(generation, spec)`。
    pub(super) panel: Option<(u64, PanelSpec)>,
    /// 最新 1 件の設定更新 `(generation, config)`。
    pub(super) config: Option<(u64, OverlayConfig)>,
    /// 最新 1 件のアクティブピア切替要求。
    pub(super) switch_peer: Option<String>,
    /// 応答待ちのプレビュー PNG 生成要求群。
    pub(super) previews: VecDeque<Sender<Result<Vec<u8>, OverlayError>>>,
    /// 停止要求を受信したか。
    pub(super) stop_requested: bool,
}

/// メールボックスの統計スナップショット（テスト・診断用）。
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MailboxStats {
    pub(super) panel_generation: u64,
    pub(super) config_generation: u64,
    pub(super) dropped_panel: u64,
    pub(super) dropped_config: u64,
}

/// 送信元とワーカースレッドで共有する非ブロッキング 1-slot 最新値メールボックス。
pub(super) struct WorkerMailbox {
    state: Mutex<MailboxState>,
    condvar: Condvar,
}

impl Default for WorkerMailbox {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerMailbox {
    /// 空のメールボックスを生成する。
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(MailboxState::default()),
            condvar: Condvar::new(),
        }
    }

    /// 最新のパネル仕様を O(1) で上書き送信し、即リターンする。
    ///
    /// 旧値は Mutex ロック外で解放するため、呼び出し元がバッファ破棄でブロックされない。
    pub(super) fn send_panel(&self, spec: PanelSpec) -> Result<u64, OverlayError> {
        let (result, evicted) = {
            let mut guard = self.lock_state();
            if guard.stopped || guard.stop_requested {
                (Err(worker_stopped_err()), None)
            } else {
                let (generation, old) = guard.panel.replace(spec);
                (Ok(generation), old)
            }
        };
        drop(evicted);
        result
    }

    /// 最新の動作設定を O(1) で上書き送信し、即リターンする。
    ///
    /// 旧値は Mutex ロック外で解放するため、呼び出し元が破棄処理でブロックされない。
    pub(super) fn send_config(&self, config: OverlayConfig) -> Result<u64, OverlayError> {
        let (result, evicted) = {
            let mut guard = self.lock_state();
            if guard.stopped || guard.stop_requested {
                (Err(worker_stopped_err()), None)
            } else {
                let (generation, old) = guard.config.replace(config);
                (Ok(generation), old)
            }
        };
        drop(evicted);
        result
    }

    /// 最新のアクティブピア切替要求を O(1) で上書き送信し、即リターンする。
    pub(super) fn send_switch_peer(&self, target_id: String) -> Result<u64, OverlayError> {
        let (result, evicted) = {
            let mut guard = self.lock_state();
            if guard.stopped || guard.stop_requested {
                (Err(worker_stopped_err()), None)
            } else {
                let (generation, old) = guard.switch_peer.replace(target_id);
                (Ok(generation), old)
            }
        };
        drop(evicted);
        result
    }

    /// プレビュー PNG 生成要求を登録し、ワーカースレッドを即起床させる。
    pub(super) fn request_preview(
        &self,
        reply: Sender<Result<Vec<u8>, OverlayError>>,
    ) -> Result<(), OverlayError> {
        let mut guard = self.lock_state();
        if guard.stopped || guard.stop_requested {
            return Err(worker_stopped_err());
        }
        if guard.previews.len() >= MAX_PENDING_PREVIEWS {
            return Err(OverlayError::Manager(
                "プレビュー生成要求が混み合っています".to_string(),
            ));
        }
        guard.previews.push_back(reply);
        drop(guard);
        self.condvar.notify_one();
        Ok(())
    }

    /// 停止要求を設定し、ワーカースレッドを即起床させる。
    pub(super) fn request_stop(&self) {
        let mut guard = self.lock_state();
        guard.stop_requested = true;
        drop(guard);
        self.condvar.notify_one();
    }

    /// ワーカースレッド終了時に停止状態を確定し、残存する応答待ち要求へ即エラーを返す。
    pub(super) fn mark_stopped(&self) {
        let (dropped_panel, dropped_config, dropped_peer, pending_previews) = {
            let mut guard = self.lock_state();
            guard.stopped = true;
            guard.stop_requested = true;
            (
                guard.panel.take(),
                guard.config.take(),
                guard.switch_peer.take(),
                std::mem::take(&mut guard.previews),
            )
        };
        drop((dropped_panel, dropped_config, dropped_peer));
        for reply in pending_previews {
            let _ = reply.send(Err(worker_stopped_err()));
        }
        self.condvar.notify_all();
    }

    /// 未処理の最新更新をロック内最小時間でまとめて取り出す。
    pub(super) fn take_batch(&self) -> MailboxBatch {
        let mut guard = self.lock_state();
        MailboxBatch {
            panel: guard.panel.take(),
            config: guard.config.take(),
            switch_peer: guard.switch_peer.take().map(|(_, id)| id),
            previews: std::mem::take(&mut guard.previews),
            stop_requested: guard.stop_requested,
        }
    }

    /// 停止要求またはプレビュー要求が届くか、`timeout` が経過するまで待機する。
    ///
    /// パネル・設定の高頻度連打で `step_frame` が 60Hz 超に暴走しないよう、
    /// 通常の最新値更新では待機を早期解除せず、次ティック到達時にまとめて回収する。
    pub(super) fn wait_until_next_tick(&self, timeout: Duration) {
        if timeout.is_zero() {
            return;
        }
        let guard = self.lock_state();
        if guard.has_urgent_work() {
            return;
        }
        let _ = self
            .condvar
            .wait_timeout_while(guard, timeout, |state| !state.has_urgent_work());
    }

    /// 未処理コマンドが存在するかを返す（テスト用）。
    #[cfg(test)]
    pub(super) fn has_pending_work(&self) -> bool {
        self.lock_state().has_any_work()
    }

    /// 現在の世代番号・ドロップ回数を返す（テスト用）。
    #[cfg(test)]
    pub(super) fn stats(&self) -> MailboxStats {
        let guard = self.lock_state();
        MailboxStats {
            panel_generation: guard.panel.generation,
            config_generation: guard.config.generation,
            dropped_panel: guard.panel.dropped,
            dropped_config: guard.config.dropped,
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, MailboxState> {
        match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn sample_spec(label: &str) -> PanelSpec {
        PanelSpec {
            title: label.to_string(),
            subtitle: "sub".to_string(),
            accent_hex: "#006494".to_string(),
            badges: Vec::new(),
            buttons: Vec::new(),
            footer_note: None,
            image: None,
        }
    }

    #[test]
    fn coalesces_high_frequency_panel_and_config_updates_to_latest_slot() {
        let mailbox = WorkerMailbox::new();

        for i in 1..=1000_u64 {
            let generation = mailbox
                .send_panel(sample_spec(&format!("frame-{i}")))
                .expect("send panel");
            assert_eq!(generation, i);
        }
        for i in 1..=250_u64 {
            let cfg = OverlayConfig {
                sort_order: i as u32,
                ..OverlayConfig::default()
            };
            let generation = mailbox.send_config(cfg).expect("send config");
            assert_eq!(generation, i);
        }
        mailbox
            .send_switch_peer("peer-a".to_string())
            .expect("switch a");
        mailbox
            .send_switch_peer("peer-b".to_string())
            .expect("switch b");

        let stats = mailbox.stats();
        assert_eq!(stats.panel_generation, 1000);
        assert_eq!(stats.dropped_panel, 999);
        assert_eq!(stats.config_generation, 250);
        assert_eq!(stats.dropped_config, 249);
        assert!(mailbox.has_pending_work());

        let batch = mailbox.take_batch();
        assert_eq!(batch.panel.as_ref().map(|(g, _)| *g), Some(1000));
        assert_eq!(
            batch.panel.as_ref().map(|(_, s)| s.title.as_str()),
            Some("frame-1000")
        );
        assert_eq!(batch.config.as_ref().map(|(g, _)| *g), Some(250));
        assert_eq!(batch.config.as_ref().map(|(_, c)| c.sort_order), Some(250));
        assert_eq!(batch.switch_peer.as_deref(), Some("peer-b"));
        assert!(!batch.stop_requested);
        assert!(!mailbox.has_pending_work());
    }

    #[test]
    fn preview_limit_and_mark_stopped_unblock_callers_immediately() {
        let mailbox = WorkerMailbox::new();
        let mut receivers = Vec::new();
        for _ in 0..MAX_PENDING_PREVIEWS {
            let (tx, rx) = mpsc::channel();
            mailbox.request_preview(tx).expect("enqueue preview");
            receivers.push(rx);
        }
        let (extra_tx, _extra_rx) = mpsc::channel();
        assert!(mailbox.request_preview(extra_tx).is_err());

        mailbox.mark_stopped();
        for rx in receivers {
            let res = rx
                .recv_timeout(Duration::from_millis(200))
                .expect("stopped reply");
            assert!(res.is_err());
        }
        assert!(mailbox.send_panel(sample_spec("late")).is_err());
        assert!(mailbox.send_config(OverlayConfig::default()).is_err());
    }
}
