"""Reviewable safety requirements for fixtures. No device or application execution."""

from __future__ import annotations


DEFAULT_SETUP = {"panel": "isolated", "audio": "buffered", "batch": "continuous", "agent": "idle"}


def case(rule: str, scenario: str, sequence: str, *, setup: str = "", **counts: int) -> dict:
    return {"rule": rule, "scenario": scenario, "setup": setup or DEFAULT_SETUP[rule],
            "events": sequence.split(), "expect": counts}


NO_DELIVERY = dict(new_upload=0, late_delivery=0, mixed_frame=0, auto_send=0)
ISOLATED_HIT = dict(panel=1, local_enter=0, remote_enter=0, submit=0, confirm_hint=0)
SAME_BATCH = dict(batches=1, early_write=0, wrong_recipient=0)
NO_REPLAY = dict(retries=0, wake=0, append=0)
FROZEN = dict(blocked_sessions=1, new_submit=0, **NO_REPLAY)
RESOLVED = dict(blocked_sessions=0, new_submit=1, **NO_REPLAY)
REQUIRED = {
    "shortcut-same": case("panel", "T04", "down_a up_a up_a", setup="private_list",
                             named=1, generic=0, private=0, suppressed=0),
    "shortcut-other": case("panel", "T04", "down_a up_b", setup="source",
                             named=0, generic=1, private=0, suppressed=0),
    "shortcut-unknown": case("panel", "T04", "down_unknown up_b", setup="private_list",
                             named=0, generic=0, private=0, suppressed=1),
    "shortcut-private": case("panel", "T04", "down_private up_a", setup="private_list",
                             named=0, generic=0, private=1, suppressed=0),
    "task-window-selected": case("panel", "T19", "select_a commit select_b commit",
                                 setup="one_window", selected=1, wrong_window=0, requested=1),
    "task-window-dropped": case("panel", "T25", "select_a revoke commit refocus commit",
                                setup="one_window", selected=1, wrong_window=0, requested=0),
    "local-window-once": case("panel", "T06", "select_a select_a commit commit select_b commit",
                              setup="local_window", selected=1, wrong_window=0, requested=1),
    "local-window-changed": case("panel", "T06", "select_a revoke commit refocus select_a commit",
                                 setup="local_window", selected=1, wrong_window=0, requested=0),
    "local-window-unknown": case("panel", "T06", "select_b commit select_a commit",
                                 setup="local_window", selected=0, wrong_window=0, requested=0),
    "one-window-twice": case("panel", "T27", "select_a select_b commit commit",
        setup="one_window", selected=1, wrong_window=0, requested=1),
    "one-window-revoke": case("panel", "T27", "select_a revoke commit refocus select_b commit",
        setup="one_window", selected=1, wrong_window=0, requested=0),
    "launch-cancel-early": case("audio", "T34", "cancel bind accept cancel", setup="voice_offer",
                                bound=0, handed_over=0, stopped=0, wrong_attempt=0),
    "launch-cancel-active": case("audio", "T34", "bind cancel old_attempt accept cancel bind", setup="voice_offer",
                                 bound=1, handed_over=0, stopped=1, wrong_attempt=0),
    "launch-current-only": case("audio", "T30", "bind bind old_attempt other_job accept accept cancel",
                                setup="voice_offer", bound=1, handed_over=1, stopped=0, wrong_attempt=0),
    "launch-lost": case("audio", "T30", "bind timeout accept cancel cancel", setup="voice_offer",
                        bound=1, handed_over=0, stopped=1, wrong_attempt=0),
    "launch-last-second": case("audio", "T16", "last_second credential_delay bind accept cancel", setup="voice_offer",
                               bound=0, handed_over=0, stopped=0, wrong_attempt=0),
    "remote-change-before-seal": case("audio", "T29", "inventory_change seal_pcm seal_pcm",
                                      setup="remote_handoff", accepted=0, refused=2),
    "remote-change-after-seal": case("audio", "T37", "seal_pcm inventory_change seal_pcm",
                                     setup="remote_handoff", accepted=1, refused=1),
    "wait-one-reply": case("audio", "T37",
        "ready elapsed_day physical_start first_frame sealed_pcm sealed_pcm",
        setup="voice_wait", ready=1, first_audio=1, accepted=1),
    "wait-late-after-blur": case("audio", "T37",
        "ready elapsed_day physical_start first_frame lost_focus sealed_pcm",
        setup="voice_wait", ready=1, first_audio=1, accepted=0),
    "panel-old-receiver": case("panel","T27","route_generation_revoked stale_panel_action",
                               setup="panel_open",panel=0,confirm_hint=0),
    "panel-isolated": case("panel", "T28", "open_panel physical_ok release",
                           panel=1, background_enter=0, submit=0),
    "panel-passthrough": case("panel", "T28", "request_nonactivating_panel", setup="native",
                              confirm_hint=0, custom_key=0, submit=0),
    "panel-context-change": case("panel", "T28", "uu_mode_changed stale_panel_action", setup="panel_open",
                                 panel=0, confirm_hint=0, custom_key=0),
    "panel-loss-before": case("panel", "T28", "open_panel isolation_lost request_confirm",
                              panel=0, confirm_hint=0, custom_key=0),
    "panel-loss-after": case("panel", "T28", "open_panel physical_ok panel_hit isolation_lost repeat release",
                             **ISOLATED_HIT),
    "panel-loss-release": case("panel", "T28",
                               "open_panel physical_ok panel_hit repeat isolation_lost release trailing_key",
                               **ISOLATED_HIT),
    "direct-only": case("panel", "T28", "physical_ok release", setup="native", target_enter=1, custom_key=0, panel=0),
    "voice-finish": case("audio", "T07", "release flush final", tail_words=1, drafts=1, auto_send=0),
    "cancel-during-drain": case("audio", "T34", "release cancel late_final", **NO_DELIVERY),
    "cancel-lease-expired": case("audio", "T34",
                                 "cancel cancel_notice_lost lease_expired late_frame late_final start_next",
                                 **NO_DELIVERY),
    "external-draft-cancel": case("audio", "T11", "start_external deliver_prefix cancel release_owned_key", setup="external_draft",
                                  new_upload=0, late_delivery=0, host_submit=0),
    "external-direct-cancel": case("audio", "T11",
                                   "confirm_direct start_external deliver_prefix revoke release_owned_key host_sent", setup="external_direct",
                                   new_upload=0, late_delivery=0, host_submit=1, reported_sent=1, claimed_recall=0),
    "external-unverified": case("audio", "T11", "choose_host request_dictation", setup="external_unknown",
                                host_handoff=1, hotkey_trigger=0, new_upload=0, claimed_recall=0),
    "tap-before-sample": case("audio", "T08", "begin begin finish payload",
                               setup="computer_tap", starts=1, drains=0, accepted=0, discarded=1),
    "tap-finish-cut": case("audio", "T07", "begin first_frame finish cancel payload finish",
                            setup="computer_tap", starts=1, drains=1, accepted=0, discarded=1),
    "tap-finish-tail": case("audio", "T08", "begin first_frame samples_until_89950ms finish elapsed_100ms payload payload",
                             setup="computer_tap", starts=1, drains=1, accepted=1, discarded=0),
    "stream-early": case("audio", "T14", "frame partial final finish ack",
                             setup="realtime", packets=1, previews=1, offers=0, discarded=1),
    "stream-cancel": case("audio", "T34", "frame partial finish final cancel ack frame",
                             setup="realtime", packets=1, previews=1, offers=0, discarded=1),
    "stream-partial": case("audio", "T30", "frame partial finish ack final",
                             setup="realtime", packets=1, previews=1, offers=0, discarded=1),
    "stream-complete": case("audio", "T13", "frame partial finish partial final ack ack",
                             setup="realtime", packets=1, previews=1, offers=1, discarded=0),
    "toggle-session": case("audio", "T08", "tap elapsed_15s tap", setup="toggle", opened=1, premature_stop=0, closed=1),
    "redirect-denied": case("audio", "T16", "post_to_allowed redirect_307 redirect_308", setup="private_endpoint",
                            forbidden_payload=0, forwarded_secret=0),
    "batch-early": case("batch", "T10", "record_1 final_1 record_2 finish_batch", **SAME_BATCH),
    "batch-late": case("batch", "T10", "record_1 record_2 final_1 finish_batch", **SAME_BATCH),
    "batch-revoke": case("batch", "T27",
                         "record_1 revoke_processing_and_storage final_1 try_cleanup_service return_to_target",
                         new_transfer=0, revived_batch=0, old_draft=0, old_history=0, wrong_recipient=0),
    "editor-stale": case("batch", "T09", "precheck move_cursor commit_editor", setup="editor", editor_writes=0),
    "editor-version": case("batch", "T07", "precheck edit_document commit_editor", setup="editor", editor_writes=0),
    "editor-unknown": case("batch", "T07", "precheck commit_no_ack commit_editor", setup="editor", editor_writes=1),
    "outbox-unknown": case("batch", "T27",
        "show confirm stop confirm old_ack show confirm",
        setup="outbox", sent=1, settled=0, unknown=1),
    "outbox-rechecked": case("batch", "T27",
        "show confirm stop show rechecked old_ack ack ack",
        setup="outbox", sent=2, settled=1, unknown=0),
    "outbox-cancelled": case("batch", "T09",
        "show decline confirm ack",
        setup="outbox", sent=0, settled=0, unknown=0),
    "outbox-refused": case("batch", "T27",
        "show confirm refused confirm old_ack",
        setup="outbox", sent=1, settled=1, unknown=0),
    "parcel-adopt-lost": case("batch", "T27",
        "receive_without_reply repeat_receive read_merge read_receive",
        setup="local_receipt", writes=1, found=1, missed=1),
    "parcel-new-edit": case("batch", "T09",
        "receive_without_reply new_edit read_receive repeat_receive",
        setup="local_receipt", writes=1, found=0, missed=1),
    "parcel-refused": case("batch", "T27",
        "refused_receive read_receive repeat_receive",
        setup="local_receipt", writes=0, found=0, missed=1),
    "clear-lost": case("batch", "T17",
        "clear_without_reply repeat_clear read_clear read_clear read_merge",
        setup="local_receipt", writes=1, found=2, missed=1),
    "clear-earlier-version": case("batch", "T09",
        "new_edit clear_without_reply repeat_clear read_clear",
        setup="local_receipt", writes=0, found=0, missed=1),
    "clear-followed-by-input": case("batch", "T17",
        "clear_without_reply new_edit read_clear repeat_clear",
        setup="local_receipt", writes=1, found=0, missed=1),
    "clear-cancelled": case("batch", "T18",
        "refused_clear repeat_clear new_view repeat_clear read_clear",
        setup="local_receipt", writes=0, found=0, missed=1),
    "draft-merge-lost": case("batch", "T10",
        "merge_without_reply repeat_merge read_merge read_merge",
        setup="local_receipt", writes=1, found=2, missed=0),
    "draft-merge-old": case("batch", "T17",
        "merge_without_reply new_edit read_merge repeat_merge",
        setup="local_receipt", writes=1, found=0, missed=1),
    "draft-merge-scope": case("batch", "T18",
        "merge_without_reply read_undo new_view read_merge repeat_merge",
        setup="local_receipt", writes=1, found=0, missed=2),
    "draft-merge-refused": case("batch", "T09",
        "refused_merge repeat_merge read_merge",
        setup="local_receipt", writes=0, found=0, missed=1),
    "draft-undo-lost": case("batch", "T18",
        "merge_without_reply undo_without_reply read_undo repeat_undo read_merge",
        setup="local_receipt", writes=2, found=1, missed=1),
    "draft-old-window": case("batch", "T09",
        "refused_merge new_view repeat_merge read_merge",
        setup="local_receipt", writes=0, found=0, missed=1),
    "draft-optimistic": case("batch", "T10",
        "try_future new_edit try_future read_merge",
        setup="local_receipt", writes=0, found=0, missed=1),
    "remove-adopted": case("batch", "T18",
        "precheck commit_editor forget_result forget_result delayed_result commit_editor",
        setup="editor", editor_writes=1, forgotten=1, late_results=0, old_draft=0),
    "keep-unadopted": case("batch", "T10",
        "precheck forget_result delayed_result",
        setup="editor", editor_writes=0, forgotten=0, late_results=0, old_draft=1),
    "remove-unknown": case("batch", "T09",
        "precheck commit_no_ack forget_result delayed_result commit_editor",
        setup="editor", editor_writes=1, forgotten=1, late_results=0, old_draft=0),
    "editor-once": case("batch", "T07", "precheck commit_editor commit_editor", setup="editor", editor_writes=1),
    "write-race": case("batch", "T09", "precheck focus_changed attempt_write", setup="paste", wrong_recipient=0, auto_write=0),
    "phrase-lost": case("agent", "T20",
                        "queue_phrase host_received ack_lost restart reconnect queue_phrase try_waking_query submit_other",
                        setup="busy", host_receipts=1, retries=0, wake=0, blocked_sessions=1, other_allowed=1),
    "phrase-idle": case("agent", "T20", "queue_phrase", setup="idle", host_receipts=0, blocked_sessions=0, wake=0),
    "model-lost": case("agent", "T19",
                       "change_model host_received ack_lost restart reconnect change_model compose_b try_submit_b submit_other",
                       model_requests=1, busy_model_requests=0, other_allowed=1, **FROZEN),
    "model-lost-busy": case("agent", "T19",
                            "change_model host_received ack_lost restart reconnect change_model compose_b try_submit_b",
                            setup="busy", model_requests=1, busy_model_requests=1, **FROZEN),
    "model-after-unknown": case("agent", "T24",
                                "submit_a ack_lost restart reconnect change_model try_submit_b",
                                model_requests=0, **FROZEN),
    "prompt-queued-error": case("agent", "T24", "submit_a error_maybe_queued compose_b restart online",
                                blocked_sessions=1, **NO_REPLAY),
    "prompt-lost-ack": case("agent", "T24", "submit_a ack_lost reconnect submit_other",
                            blocked_sessions=1, other_allowed=1, **NO_REPLAY),
    "prompt-review-unknown": case("agent", "T24",
                                  "submit_a error_maybe_queued review_inconclusive restart try_submit_b", **FROZEN),
    "prompt-incomplete-page": case("agent", "T24",
                                   "submit_a ack_lost page_incomplete restart try_submit_b", **FROZEN),
    "prompt-receive-crash": case("agent", "T24",
                                 "persist_pending submit_a host_received crash_before_receipt restart "
                                 "reconnect_new_epoch try_waking_query try_submit_b submit_other",
                                 waking_query=0, other_allowed=1, **FROZEN),
    "prompt-partial-proof": case("agent", "T24", "two_unresolved terminal_a try_submit_b", **FROZEN),
    "prompt-terminal": case("agent", "T24", "one_unresolved terminal_a reconnect confirm_new_b", **RESOLVED),
    "prompt-not-received": case("agent", "T24", "one_unresolved proof_not_received reconnect confirm_new_b",
                                **RESOLVED),
    "interrupt-lost": case("agent", "T24",
                           "interrupt_a host_received ack_lost interrupt_a restart reconnect try_submit_b",
                           setup="turn_checked", interrupt_requests=1, **FROZEN),
    "no-interrupt-during-hold": case("agent", "T21",
                                     "submit_a ack_lost interrupt_a",
                                     setup="turn_checked", interrupt_requests=0, blocked_sessions=1, host_receipts=1),
    "cancel-stale-turn": case("agent", "T21", "stop_a_requested finish_a start_b stop_a_arrives", setup="turn_checked",
                              cancel_b=0, kill_process=0),
    "cancel-admission-only": case("agent", "T21", "request_stop", setup="admission_only", cancel_b=0, kill_process=0,
                                  session_cancel=0, host_handoff=1),
    "cancel-session-only": case("agent", "T23", "request_stop", setup="shared_session", cancel_b=0, kill_process=0,
                                session_cancel=0, host_handoff=1),
    "view-without-mark": case("agent", "T25", "mark_first mark_second mark_receipt", setup="view_only",
                              first_marks=0, second_marks=0, receipts=0, unconfirmed=0),
    "view-choose-once": case("agent", "T25", "mark_second mark_first mark_receipt mark_receipt mark_second",
                            setup="one_mark", first_marks=0, second_marks=1, receipts=1, unconfirmed=0),
    "view-after-stop": case("agent", "T27", "stop_view mark_first late_mark_receipt mark_second",
                            setup="one_mark", first_marks=0, second_marks=0, receipts=0, unconfirmed=0),
    "view-lost-receipt": case("agent", "T27", "mark_first drop_view stop_view late_mark_receipt mark_first mark_second",
                              setup="one_mark", first_marks=1, second_marks=0, receipts=0, unconfirmed=1),
    "open-pending": case("agent", "T25", "jump_to_oldest", setup="mixed_pending", correct_target=1, reply=0, approve=0, interrupt=0),
}
for event in ("cancel", "panic", "private", "revoke"):
    REQUIRED["voice-" + event] = case(
        "audio", "T11" if event in {"cancel", "panic"} else "T34",
        f"{event} late_frame late_final start_next", **NO_DELIVERY,
    )

for scope in ("machine", "window", "conversation", "privacy"):
    REQUIRED["batch-switch-" + scope] = case(
        "batch", "T27" if scope == "machine" else "T09", f"record_1 switch_{scope} record_2 final_1",
        shared_batches=0, wrong_recipient=0, early_write=0,
    )


def check_cases(data: dict, scenarios: set[str]) -> list[str]:
    if (not isinstance(data, dict) or set(data) != {"version", "cases"}
            or type(data["version"]) is not int or data["version"] != 2 or not isinstance(data["cases"], list)):
        return ["malformed case file"]
    errors = []
    seen = set()
    for item in data["cases"]:
        if not isinstance(item, dict) or set(item) != {"id", "rule", "scenario", "context", "setup", "events", "expect"}:
            errors.append("missing or unexpected case fields")
            continue
        name = item["id"]
        if not isinstance(name, str) or name not in REQUIRED or name in seen:
            errors.append("unknown or duplicate case")
            continue
        seen.add(name)
        if not isinstance(item["context"], str) or not item["context"].strip():
            errors.append(f"{name}: need context")
        for key, expected in REQUIRED[name].items():
            if item[key] != expected:
                errors.append(f"{name}: {key} differs from safety rules")
        if REQUIRED[name]["scenario"] not in scenarios:
            errors.append(f"{name}: missing scenario")
        counts = item["expect"]
        if not isinstance(counts, dict) or not all(type(value) is int for value in counts.values()):
            errors.append(f"{name}: integer counters required")
    if REQUIRED.keys() - seen:
        errors.append(f"missing cases {sorted(REQUIRED.keys() - seen)}")
    return errors
