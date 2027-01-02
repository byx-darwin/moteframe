"""Required device outcomes. Keep this inventory independent of live test discovery."""
from collections import Counter
import re


# Sets shared by multiple feature profiles. The four deferred image cases have
# their own exact-run gate in guide_cases.py after the ARM fixtures are built.
ADMISSION = (
    "a_one_byte_buffer_uses_board_timing_and_abort_discards_progress",
    "checkpoint_and_erase_boundaries_are_both_required",
    "image::finish_hashes_exact_bytes_checks_crc_and_inspects_every_erased_tail_byte",
    "image::fresh_signed_admission_on_reconnect_does_not_trust_an_old_sequence",
    "image::reject_a_bad_map_or_identity_before_any_io",
    "image::reject_misaligned_stack_bad_thumb_and_staging_vectors_before_erase",
    "image::whole_sector_short_final_page_and_maximum_candidate_reopen_without_writes",
    "incomplete_finish_is_rejected_before_a_permissive_installer_can_accept",
    "injection::damaged_active_is_repaired_from_confirmed_source_or_isolated",
    "injection::invalid_proofs_prefix_records_and_source_data_never_reach_first_erase",
    "injection::new_and_old_admissions_reject_wrong_identity_or_trust_before_mutation",
    "injection::one_call_per_step_revocation_deadlines_and_ambiguous_outcomes",
    "injection::only_changed_sectors_are_rebuilt_and_both_length_directions_clean_tails",
    "injection::stack_mandatory_vectors_and_thumb_entry_are_rechecked_even_for_signed_images",
    "injection::wrapped_clock_deadline_frozen_clock_and_revocation_precedence",
    "lifecycle::a_copy_is_not_a_release_and_publication_does_not_install",
    "lifecycle::independent_health_confirmation_and_unconfirmed_reset",
    "lifecycle::reject_overlaps_aliases_short_copies_bad_vectors_and_wrapping_maps",
    "maintenance::a_failed_readback_after_marking_cannot_clear_the_media_fault",
    "maintenance::a_partial_data_step_suspends_and_aborts_without_losing_the_resume_boundary",
    "maintenance::a_published_install_from_a_previous_session_blocks_exit",
    "maintenance::an_unacknowledged_finish_survives_suspend_and_abort_after_publication",
    "ram_loss_reconstructs_only_the_committed_sector_then_finish_is_read_only",
    "reboot::cut_each_install_confirmation_and_rollback_command_including_lost_ack",
    "reboot::initial_provisioning_never_reformats_an_incomplete_or_missing_journal",
    "reboot::missing_launch_marker_never_grants_a_second_trial_or_late_confirmation",
    "reboot::resume_rechecks_both_copies_and_skips_already_identical_sector",
    "reconnect_requires_the_same_signed_release_and_retains_the_verified_checkpoint",
    "recovery::a_consistent_but_wrong_download_prefix_never_authorizes_publication",
    "recovery::a_read_failure_after_marker_commit_requires_read_only_reconciliation",
    "recovery::a_valid_record_is_not_proof_of_a_valid_prefix_or_authorization",
    "recovery::commit_rechecks_the_predecessor_before_an_erase",
    "recovery::every_body_and_marker_prefix_selects_only_committed_progress",
    "recovery::every_reconciled_erase_prefix_keeps_the_other_checkpoint",
    "recovery::every_reset_between_commands_retains_only_a_verified_prefix",
    "recovery::generation_wrap_conflict_foreign_and_dirty_media_fail_closed",
    "rejects_unsigned_stale_foreign_and_out_of_range_releases_before_any_mutation",
    "roles::a_b_a_swaps_logical_copies_without_lowering_the_floor_or_replaying_health",
    "roles::a_single_promotion_must_have_a_reachable_generation",
    "roles::checksum_valid_conflicts_exhaustion_and_changed_predecessor_are_refused",
    "roles::generation_budget_precedes_the_first_repair_mutation",
    "roles::logs_do_not_disclose_identity_receipts_or_key_bytes",
    "roles::no_proof_retirement_until_new_anchor_and_no_implicit_floor_change",
    "stream::a_bad_stream_is_terminal_and_never_publishes",
    "stream::an_unissued_read_can_be_abandoned_revoked_or_timed_out",
    "stream::authorization_and_admission_refusal_are_distinct_from_ambiguous_submission",
    "stream::busy_calls_never_start_a_second_operation_or_retain_the_callers_slice",
    "stream::delayed_notification_from_a_cannot_end_or_abort_b",
    "stream::diagnostic_output_does_not_expose_release_identity_or_data",
    "stream::erase_and_program_overlap_every_possible_command_cut",
    "stream::issue_is_irreversible_even_on_drop_timeout_revocation_or_late_completion",
    "stream::timeout_wrap_and_frozen_clock_do_not_issue_a_command",
    "stream::uncertain_standalone_reads_lock_the_owner_even_when_no_write_is_pending",
    "tiny_target_accepts_a_multi_page_write_once_in_single_page_windows",
    "two_byte_reads_verify_known_crc_and_digest_and_expose_the_padding",
    "valid_length_and_crc_do_not_authorize_an_unverified_digest_or_role",
    "verifies_offline_and_only_opens_the_next_link_after_exact_proof_replay",
)

AB = (
    "both_directions_can_resume_and_confirm_or_fall_back",
    "corrupt_pending_slot_can_be_replaced_after_falling_back",
    "final_scan_yields_before_the_journal_changes",
    "finish_can_yield_before_publication_and_restart_after_suspend",
    "incompatible_slot_and_oversized_manifest_are_rejected_without_erase",
    "incomplete_or_changed_payload_cannot_publish_a_trial",
    "interrupted_journal_publication_keeps_booting_confirmed_slot",
    "pending_begin_yields_and_protects_the_published_trial",
    "reset_discards_offset_then_full_slot_resumes_and_finishes_once",
    "short_window_admits_begin_but_data_waits_to_erase",
)

AB_SIGNED = (
    "signed_ab_release_binds_the_inactive_slot_and_requires_readback_digest",
)

PERIPHERAL = (
    "test_should_propagate_malformed_link_control_through_the_actual_host_runner",
    "test_should_run_upstream_host_mtu_read_write_subscription_notification_and_disconnect",
)

HOST = (
    "both_event_streams_preserve_update_failure_status",
    "test_should_drop_all_owned_host_lanes_before_reporting_first_completion",
    "test_should_drop_all_owned_host_lanes_when_pending_aggregate_is_cancelled",
    "test_should_poll_each_pending_lane_in_upstream_order",
    "test_should_stop_on_first_ready_lane_and_preserve_its_result",
)

CENTRAL = (
    "async_command_observes_controller_state_at_first_poll",
    "central::active_scan_reports_legacy_payload_and_releases_radio_for_initiation",
    "central::cancellation_and_radio_failure_end_only_the_outstanding_attempt",
    "central::central_does_not_answer_as_an_encrypted_or_phy_capable_peripheral",
    "central::create_checks_scan_window_before_starting_hardware",
    "central::direct_initiation_applies_validated_request_and_encodes_central",
    "central::direct_initiation_rejects_unsolicited_wrong_peer_timing_or_role",
    "central::legacy_connection_complete_keeps_the_peripheral_role",
    "central::rejects_invalid_scan_interval_before_programming_radio",
    "central::role_handoff_preserves_the_live_link_if_host_backpressure_blocks_retirement",
    "central::role_handoff_rejects_wrong_role_and_drains_disconnect_before_reporting_idle",
    "central::role_handoff_waits_for_scan_stop_and_initiation_cancel_delivery",
    "central::scan_overflow_and_stop_do_not_leak_old_advertisements_into_a_new_scan",
    "central::unsupported_radio_and_scan_commands_cannot_report_success",
    "completes_one_host_packet_after_both_radio_fragments_are_acknowledged",
    "control_queue_exhaustion_ends_only_the_connection",
    "crates/ble-controller/src/hci.rs - hci::HciController - compile fail",
    "feature_and_phy_responses_follow_radio_capabilities",
    "full_tx_queue_disconnect_and_late_ack_cannot_complete_a_new_write",
    "local_disconnect_with_full_control_fifo_preserves_inflight_ack",
    "reset_waits_for_the_first_poll",
    "sync_and_iso_writes_report_unsupported_on_the_first_poll",
    "test_should_bound_host_credits_and_process_control_without_host_acl_credit",
    "test_should_bound_owned_advertising_data_and_static_random_identity",
    "test_should_deliver_real_hci_connection_acl_and_ack_credit_events",
    "test_should_keep_bounded_fifo_order_through_full_and_ring_wrap",
    "test_should_keep_partial_advertising_failure_latched_even_for_disable",
    "test_should_latch_uncertain_hardware_failure_until_successful_reset",
    "test_should_preserve_owned_payload_and_set_then_clear_only_the_md_bit",
    "test_should_reject_invalid_link_payloads_and_keep_empty_continuations_explicit",
    "test_should_reject_stale_work_and_invalidate_inflight_on_disconnect",
    "test_should_reject_truncated_known_control_procedures",
    "test_should_release_cancelled_read_and_reject_invalid_acl_without_ownership_transfer",
    "test_should_replace_cancelled_reader_waker_without_borrow_during_destructor_reentry",
    "test_should_replace_cancelled_writer_waker_without_borrow_during_destructor_reentry",
    "test_should_retry_full_fifo_and_credit_only_matching_air_ack",
    "test_should_use_real_typed_startup_commands_and_reject_unsupported_before_side_effects",
    "test_should_validate_standard_parameters_without_chip_register_units",
    "test_should_wait_for_host_reset_when_rx_future_is_polled_first",
    "parallel_central_trials_keep_the_full_packet_pool_for_each_peer",
    "upstream_central_rejects_invalid_reads_before_enabling_notifications",
    "upstream_central_scans_reconnects_and_receives_notifications_from_the_current_handles",
)

DUAL = (
    "upstream_role_handoff_releases_a_late_peripheral_before_central_can_connect_again",
    "upstream_role_handoff_releases_the_only_host_slot_after_a_late_initiation",
)

SWITCH = (
    "capture_buffer::batch_spans_sequence_wrap_and_preserves_the_next_head",
    "ring_wrap_decimation_and_deferred_save_across_stop",
    "capture_cancels_maintenance_and_resumes_with_the_latest_stride",
    "mic_ota::capture_save_cancel_and_restart_on_shared_nor",
    "config_handoff::sequential_config_and_ota_handoff_preserves_both_partitions",
    "reset_replay::seeded_resets_reopen_the_last_durable_generation",
    "incomplete_download_and_unconfirmed_finish_hold_maintenance",
    "publication_after_exit_request_cannot_start_a_central_session",
    "role_exit_reconciles_a_suspended_download_and_the_durable_install_record",
    "waits_for_hci_to_drain_in_both_directions",
)

BOOT = (
    "boot_journal::tests::a_persisted_attempt_falls_back_until_the_running_trial_confirms",
    "boot_journal::tests::append_requires_the_current_state_and_generation",
    "boot_journal::tests::dirty_initial_flash_remains_untouched",
    "boot_journal::tests::initializes_empty_flash_and_alternates_sectors",
    "boot_journal::tests::interrupted_writes_preserve_the_latest_committed_peer",
    "boot_journal::tests::latest_generation_orders_across_wraparound",
    "boot_journal::tests::read_error_during_preflight_blocks_the_update",
    "boot_journal::tests::read_fault_cannot_be_treated_as_an_invalid_copy",
    "boot_journal::tests::rejects_conflicting_generations_without_writing",
    "boot_journal::tests::rejects_corrupted_generation_or_image_digest_even_with_commit_tag",
    "boot_policy::tests::checks_initial_stack_and_slot_specific_thumb_reset",
    "boot_policy::tests::confirmed_trial_remains_selected_after_reset_and_can_stage_the_other_slot",
    "boot_policy::tests::empty_erased_or_partial_record_never_selects_a_slot",
    "boot_policy::tests::pending_trial_requires_a_durable_attempt",
    "boot_policy::tests::persisted_bytes_are_canonical_little_endian",
    "boot_policy::tests::physical_slots_bound_images_without_overlapping_configuration",
    "boot_policy::tests::rejects_same_slot_and_malformed_records",
    "boot_policy::tests::reset_after_attempt_selects_confirmed_image",
    "boot_policy::tests::verifies_digest_over_exact_image_and_rejects_wrong_link_address",
    "gatt_runner::maintenance::tests::host_admission_does_not_complete_an_att_response",
    "gatt_runner::maintenance::tests::link::ota_reply_loss_resumes_and_local_stop_waits_for_real_disconnect",
    "gatt_runner::maintenance::tests::link::parallel_maintenance_links_reuse_the_complete_packet_pool",
    "gatt_runner::maintenance::tests::link::peripheral_runner_advertises_again_after_losing_an_ota_reply",
    "gatt_runner::maintenance::tests::lost_receipt_unblocks_a_pending_host_send",
    "gatt_runner::maintenance::tests::stopping_wins_before_dequeueing_a_ready_write",
)

RUNNER = (
    "pool_pressure::exhaustion_and_stale_acks_do_not_cross_sessions",
    "a_fresh_receiver_requires_idle_nor_and_the_durable_boot_record",
    "actual_slot_receiver_resumes_and_blocks_central_until_reboot",
    "echo_client_rediscovers_handles_after_an_ota_role_handoff",
    "the_same_runner_restarts_central_only_after_maintenance_can_exit",
    "wrong_read_after_ota_handoff_counts_only_as_a_failed_round",
)

RUNNER_SIGNED = (
    "signed_ota_drains_the_offer_reply_and_replays_the_proof_after_reconnect",
)

TRACE = (
    "ota_roles::ab::admission_counters_distinguish_policy_failures_from_bad_signatures",
    "ota_roles::ab::write_trace_preserves_the_swd_counter_layout",
)

RADIO = (
    "board_offers_full_length_only_when_enabled_and_keeps_rx_queue_compact",
    "board_offers_two_m_unless_explicitly_fixed_to_one_m",
    "connect_request_diagnostics_distinguish_hardware_and_decoder_rejections",
    "gatt_board_radio::tests::a_valid_retry_in_the_same_event_does_not_move_the_next_receive_window",
    "gatt_board_radio::tests::full_rx_ring_and_single_tx_descriptor_preserve_every_byte_until_consumed",
    "gatt_board_radio::tests::late_unsubmitted_slots_advance_csa1_across_counter_and_channel_wrap",
    "gatt_board_radio::tests::length_deadline_surfaces_invalid_ready_descriptor_offset",
    "gatt_board_radio::tests::length_response_clock_follows_the_first_ready_rx_after_commit",
    "gatt_board_radio::tests::notify_completion_follows_the_final_fragment",
    "gatt_board_radio::tests::queued_rx_uses_the_phy_of_its_receive_event",
    "gatt_board_radio::tests::repeated_data_can_track_the_anchor_but_is_never_delivered_twice",
    "gatt_board_radio::tests::supervision_timeout_retires_held_descriptors_before_new_session",
    "gatt_runner::maintenance::tests::link::ota_data_follows_the_att_mtu_of_each_connection",
    "parallel_links_cannot_reset_another_radios_dle_observations",
    "reset_recovers_the_radio_after_an_advertising_slot_never_completes",
)

CHIP = (
    "additional_ports_and_shared_gpio",
    "bad_clock_never_touches_pins",
    "bounded_uart_no_implicit_retry",
    "debug_pads_are_protected_before_a_jtag_route_is_requested",
    "every_route_matches_signal_order_and_alt",
    "exact_systick_divider_and_24_bit_limit",
    "explicit_debug_reuse_and_full_jtag_are_mutually_exclusive",
    "failed_readback_stops_initialization",
    "gpio_banks_and_pin_numbers_are_independent_of_package_numbers",
    "gpio_preserves_neighbors",
    "numbered_pads_are_package_specific",
    "ordered_route_pairs_preserve_resources_on_rejection",
    "pa2_pwm2_allows_independent_pb2_gpio_and_both_uarts",
    "pwm_cannot_be_claimed_twice_on_different_pads",
    "pwm_conflict_keeps_the_channel_and_releases_the_alternate_pad",
    "reject_conflicts_without_leaking_partial_claims",
    "sdk_clock_gates_mux_and_divisor",
)

I2C_STEP = (
    "step_i2c_abandoned_receive_keeps_reservation_until_recovery",
    "step_i2c_abort_causes_and_fifo_faults_outrank_stop",
    "step_i2c_cancellation_wins_deadline_and_blocks_late_success",
    "step_i2c_configuration_drift_blocks_next_target",
    "step_i2c_conflict_and_invalid_requests_do_no_io",
    "step_i2c_disable_and_both_lines_must_follow_idle_stop",
    "step_i2c_early_stop_or_missing_last_byte_never_completes",
    "step_i2c_enable_tx_capacity_and_rx_data_yield",
    "step_i2c_first_command_rechecks_idle_and_lines_after_backpressure",
    "step_i2c_first_error_survives_cancel_and_stuck_disable",
    "step_i2c_frozen_clock_still_exits_both_windows",
    "step_i2c_gate_or_mux_loss_never_steals_a_pin",
    "step_i2c_late_abort_during_release_is_not_success",
    "step_i2c_late_stop_resamples_last_rx_without_reissuing",
    "step_i2c_lost_prefix_never_submits_tail_as_new_transaction",
    "step_i2c_maximum_buffers_remain_bounded_and_private",
    "step_i2c_partial_rx_cancel_preserves_unread_bytes",
    "step_i2c_recovery_rejects_late_abort_or_stale_stop",
    "step_i2c_setup_readback_and_target_failure_block_commands",
    "step_i2c_stuck_lines_forbid_handoff_and_recovery",
    "step_i2c_timeout_wrap_and_missing_stop_never_replay_a_write",
    "step_i2c_two_targets_stagger_after_stop_and_disable",
)

EXTERNAL_ADC = (
    "external_adc_acquisition_rolls_back_only_owned_fields",
    "external_adc_corrupt_trim_or_channel_discards_completed_sample",
    "external_adc_default_jtag_and_pin_conflicts_are_atomic",
    "external_adc_failed_gate_or_fifo_setup_is_not_retried",
    "external_adc_gate_loss_or_stolen_mux_quarantines_instead_of_rewriting",
    "external_adc_irq_or_fifo_drift_isolated_before_regating",
    "external_adc_otp_offset_is_signed_and_saturates",
    "external_adc_pc5_keeps_full_debug_and_prior_gate",
    "external_adc_refuses_live_or_unknown_handoffs",
    "external_adc_rejects_configuration_and_start_write_faults",
    "external_adc_restore_failure_and_abandonment_keep_reservation",
    "external_adc_rollback_failure_retains_converter_and_pin",
    "external_adc_stale_and_overflow_never_publish_data",
    "external_adc_stop_failure_preserves_first_error_and_blocks_both_routes",
    "external_adc_timeout_requires_release_before_reacquisition",
    "external_adc_two_routes_preserve_peers_and_release",
    "external_adc_unstable_trim_prevents_start",
    "external_adc_zero_and_last_poll_boundary",
)

EDGES = (
    "a_late_neighbor_is_preserved_and_same_pin_pulses_can_coalesce",
    "ack_losing_an_already_pending_neighbor_faults_the_dispatch",
    "ambiguous_ack_never_double_counts_or_retries",
    "edge_reservations_preserve_jtag_and_reject_aliases",
    "failed_edge_setup_restores_debug_without_retry",
    "faulty_ack_isolated_from_other_pending_source",
    "invalidated_input_or_clock_blocks_irq_credit",
    "peripherals::edges::tests::counter_wraps_saturate_and_flag_loss",
    "peripherals::edges::tests::interrupted_publication_has_no_torn_snapshot",
    "reject_foreign_routes_and_invalid_configuration_before_writing",
    "shutdown_detects_lost_configuration_without_irq",
    "simultaneous_edges_count_independently_and_restore_debug",
    "stale_ack_failure_does_not_arm_or_release_the_source",
    "stale_and_final_edges_are_discarded_and_reported",
    "stop_fault_is_terminal_and_retains_ownership",
    "stuck_direction_cannot_confirm_debug_restore",
)

GPIO = (
    "debug_gpio_rejects_unknown_mux_and_failed_restoration",
    "debug_gpio_restores_only_its_saved_pad_after_mode_changes",
    "gpio_clock_loss_prevents_unconfirmed_stop_and_replay",
    "gpio_fault_allows_only_controlled_shutdown",
    "gpio_pull_down_is_not_floating",
    "lost_gpio_config_never_enables_an_unverified_output",
    "pa2_duty_and_pb2_gpio_run_with_the_monitor_armed",
    "pb2_inactive_latch_precedes_drive_and_sample_is_independent",
    "restricted_pads_reject_unpowered_or_foreign_functions",
)

QSPI_MODEL = (
    "nor_bad_geometry_boot_protection_and_partial_grants_fail_closed",
    "nor_boundary_stop_preserves_verified_prefix_without_continuation",
    "nor_diagnostics_do_not_print_storage_or_source_bytes",
    "nor_each_uart_needs_hardware_headroom_with_an_inflight_character",
    "nor_either_edge_latch_can_veto_the_blackout",
    "nor_exact_grant_cannot_be_widened_for_erase_or_program",
    "nor_execution_clock_and_unbounded_costs_are_not_admissible",
    "nor_forbidden_transition_on_last_page_prevents_first_write",
    "nor_preissue_faults_change_neither_bytes_nor_window",
    "nor_program_cut_every_byte_retains_verified_prefix_and_blocks_reentry",
    "nor_sector_cut_blocks_later_sector_even_when_all_bytes_look_erased",
    "nor_splits_unaligned_pages_and_sector_crossings",
    "nor_stale_cache_timeout_and_mismatches_poison_both_operations",
    "nor_tick_supervision_and_independent_watchdog_require_positive_slack",
    "nor_unserviced_pages_share_time_fifo_and_edge_limits",
)

QSPI_DISCOVERY = (
    "discovery_bad_first_status_and_stuck_wip_fail_closed",
    "discovery_budget_is_shared_and_terminal_observations_are_not_retried",
    "discovery_checks_all_profiles_even_after_a_valid_match",
    "discovery_empty_catalog_retains_only_untrusted_evidence_and_redacts_debug",
    "discovery_matches_reviewed_part_and_rechecks_id_before_sr2",
    "discovery_refuses_unreviewed_mode_or_ambiguous_catalog_before_io",
    "discovery_status_or_id_change_after_first_contact_is_terminal",
    "discovery_unknown_or_incompatible_id_stops_before_sr2",
    "registers_accept_fresh_wire_order_only_and_preserve_exclusivity",
    "registers_isolate_every_fault_and_recheck_admission_before_issue",
    "registers_latch_access_misuse_and_never_reuse_a_claim",
    "registers_reject_stale_duplicate_reserved_and_nonread_frames",
    "registers_timeout_disallows_late_data_even_with_a_frozen_clock",
)

QSPI_READ = (
    "qspi_cache_controller_and_final_drain_are_bounded",
    "qspi_deadline_excludes_late_completion_and_repeated_commands",
    "qspi_exact_identity_and_both_protection_bytes_must_match",
    "qspi_first_failure_prevents_reissue_or_stale_success",
    "qspi_full_span_protection_and_boot_are_symmetric",
    "qspi_invalid_exclusions_never_reach_the_port",
    "qspi_isolation_survives_faults_at_each_command_boundary",
    "qspi_last_idle_is_required_even_after_matching_id",
    "qspi_last_observation_cannot_start_an_uncollectable_read",
    "qspi_lost_duplicate_wrong_and_changed_replies_isolate",
    "qspi_model_refuses_busy_id_and_overlapping_launches",
    "qspi_model_returns_only_verified_immutable_ranges",
    "qspi_no_truncation_at_24_bits_or_integer_wrap",
    "qspi_nor_busy_waits_only_within_both_budgets",
    "qspi_only_status_and_identity_after_cache_and_nor_idle",
    "qspi_rejects_bad_profiles_before_io",
)

PWM2 = (
    "claim_rejects_channel_alias_in_both_orders",
    "cold_stop_is_verified_without_ever_starting_pwm",
    "duty_update_stops_on_stale_alias_or_partial_reload",
    "failed_mux_activation_stops_timer_and_restores_gpio_low",
    "failed_start_records_residuals_without_repeating_writes",
    "invalid_requests_and_live_conflicts_never_take_over",
    "one_khz_updates_while_isolated_and_preserves_neighbors",
    "stuck_stop_and_lost_gates_leave_independent_diagnostics",
)

OPTIONS = (
    "adc_saturation_and_fifo_fault",
    "adc_trims_and_stops_on_timeout",
    "bad_reload_does_not_arm_or_feed",
    "i2c_abort_is_not_success_and_never_retried",
    "i2c_restart_stop_and_lengths",
    "i2c_timeout_requires_released_lines",
    "last_stop_between_status_and_flags_resamples_fifo",
    "maximum_write_has_one_stop",
    "nack_wins_over_failed_disable",
    "premature_stop_must_preempt_ready_fifo",
    "pwm_does_not_reset_heartbeat",
    "pwm_one_tick_phases_are_zero_encoded",
    "spi_errors_keep_first_failure_and_poison",
    "spi_stuck_busy_releases_cs_and_poison",
    "spi_transaction_owns_cs_until_flush",
    "tx_error_in_ready_status_is_terminal",
    "watchdog_never_reconfigures_running_device",
)

UART1 = (
    "uart1_baud_uses_best_valid_divisor",
    "uart1_busy_or_unconfirmed_bank_blocks_alias_writes_and_restores_route",
    "uart1_corrupted_bank_cannot_submit_or_mask_through_dlh",
    "uart1_each_irq_moves_at_most_one_fifo",
    "uart1_empty_tx_irq_is_not_progress",
    "uart1_explicit_recovery_waits_for_idle_without_replaying_tx",
    "uart1_failed_mask_is_never_retried_on_shutdown",
    "uart1_failed_start_restores_only_owned_registers",
    "uart1_gate_mux_divisor_and_stop",
    "uart1_irq_rx_timeout_and_ring_wrap",
    "uart1_lost_route_prevents_reset_rearm_and_release",
    "uart1_lsr_errors_including_idle_poll_are_never_hidden",
    "uart1_overflow_discards_partial_stream_until_recovery",
    "uart1_partial_restore_retains_ownership",
    "uart1_quiet_window_blocks_io_until_clean_commit",
    "uart1_recovery_failure_does_not_replace_first_cause",
    "uart1_recovery_rejects_residual_data_and_active_receiver",
    "uart1_rejects_bad_inputs_before_mmio",
    "uart1_reset_window_and_late_line_readback_do_not_drop_rx_start",
    "uart1_rx_only_never_routes_tx_even_during_recovery",
    "uart1_rx_only_rejects_output_and_lost_isolation",
    "uart1_stuck_irq_quarantines_without_retry",
    "uart1_terminal_isolation_never_releases_a_live_route",
    "uart1_tx_backpressure_and_physical_idle",
    "uart1_tx_deadline_keeps_unknown_bytes_out_of_next_transfer",
    "uart1_unread_hardware_byte_blocks_stop",
)

UART2 = (
    "uart2_bounded_irq_and_rx_overflow_invalidate_stream",
    "uart2_error_quiet_window_and_first_cause",
    "uart2_fault_does_not_reset_or_drain_uart1",
    "uart2_interleaved_ring_wrap_and_physical_idle",
    "uart2_lost_pin_blocks_release_and_recovery",
    "uart2_mixed_route_reserves_both_pads_atomically",
    "uart2_mux_divisor_and_masked_restore",
    "uart2_preflight_rejects_without_writes",
    "uart2_recovery_does_not_retry_uncertain_mask",
    "uart2_rx_only_preserves_parked_pc15",
    "uart2_setup_alias_and_rollback_faults",
    "uart2_shared_gpio_owner_must_stop_last",
    "uart2_start_line_error_survives_failed_rollback",
    "uart2_timeout_and_invalid_bank_never_replay",
)

FAULTS = (
    "__main__.ModelFaults.test_exti2_vector",
    "__main__.ModelFaults.test_hardfault_is_not_bad_data",
    "__main__.ModelFaults.test_kernel",
    "__main__.ModelFaults.test_kernel_bare",
    "__main__.ModelFaults.test_kernel_environment",
    "__main__.ModelFaults.test_kernel_owner",
    "__main__.ModelFaults.test_kernel_port",
    "__main__.ModelFaults.test_kernel_preserved_timestamp",
    "__main__.ModelFaults.test_kernel_redirect",
    "__main__.ModelFaults.test_kernel_version",
    "__main__.ModelFaults.test_late_wake",
    "__main__.ModelFaults.test_msp",
    "__main__.ModelFaults.test_optional_faults",
    "__main__.ModelFaults.test_reference_boot_reservation",
    "__main__.ModelFaults.test_reference_bss",
    "__main__.ModelFaults.test_reference_faults",
    "__main__.ModelFaults.test_reference_rtos_clock",
    "__main__.ModelFaults.test_reference_stopped",
    "__main__.ModelFaults.test_rtos_clock",
    "__main__.ModelFaults.test_runtime_exceptions",
    "__main__.ModelFaults.test_runtime_layout",
    "__main__.ModelFaults.test_runtime_owners",
    "__main__.ModelFaults.test_shadow_bridge",
    "__main__.ModelFaults.test_shadow_headers",
    "__main__.ModelFaults.test_skipped_bss",
    "__main__.ModelFaults.test_slow_clock",
    "__main__.ModelFaults.test_static_task_contract",
    "__main__.ModelFaults.test_task_stack",
    "__main__.ModelFaults.test_uart1_faults",
    "__main__.ModelFaults.test_uart1_feature",
    "__main__.ModelFaults.test_uart1_overlay",
    "__main__.ModelFaults.test_uart1_rx_hex",
    "__main__.ModelFaults.test_uart1_vector",
    "__main__.ModelFaults.test_uart2_dual",
    "__main__.ModelFaults.test_uart2_faults",
    "__main__.ModelFaults.test_uart2_feature",
    "__main__.ModelFaults.test_uart2_vector",
    "__main__.ModelFaults.test_uart_irq_ownership",
    "__main__.ModelFaults.test_uart_irq_vectors",
    "__main__.ModelFaults.test_wrong_timer_vector",
)

RECOVERY = (
    "test_gatt_notify_trial.NotifyTrialTests.test_ble_stack_guard_rejects_only_margins_below_the_minimum",
    "test_gatt_notify_trial.NotifyTrialTests.test_reports_event_wake_counters_only_for_the_event_image",
    "test_gatt_notify_trial.NotifyTrialTests.test_uses_the_notification_ack_even_if_advertising_was_not_sampled",
    "test_gatt_notify_trial.NotifyTrialTests.test_waits_for_fresh_tx_on_the_reconnected_session",
    "test_gatt_notify_trial.StackReportTests.test_matched_elf_watermark_and_ble_guard",
    "test_pack_probe.BootV2PackageTests.test_full_b_fixture_pins_b_vector_and_rejects_a",
    "test_pack_probe.BootV2PackageTests.test_full_fixture_preserves_a_and_excludes_b",
    "test_pack_probe.BootV2PackageTests.test_packages_confirmed_and_trial_images_without_touching_retained_regions",
    "test_pack_probe.BootV2PackageTests.test_refuses_an_application_linked_for_the_other_slot",
    "test_pack_probe.PackageTests.test_header_binds_same_probe_to_full_backup",
    "test_pack_probe.PackageTests.test_includes_contiguous_flash_backed_ram_initializers",
    "test_pack_probe.PackageTests.test_packages_two_sectors_and_restores_full_original",
    "test_pack_probe.PackageTests.test_rejects_corrupt_header_or_stock_payload",
    "test_pack_probe.PackageTests.test_rejects_extra_ram_load",
    "test_pack_probe.PackageTests.test_rejects_non_empty_ota_sector_and_incompatible_header",
    "test_pack_probe.PackageTests.test_rejects_wrong_load_address_truncated_segment_or_invalid_vectors",
)

IMAGES = ("built_images_upgrade_in_both_directions", "built_role_images_update_and_roll_back_in_each_slot")
SIGNED_IMAGES = IMAGES + ("release_packager_matches_device_layout_for_all_roles_and_slots",
                          "signed_role_images_resume_and_roll_back_in_each_slot")
FLASH = ("Flash ranges, application-before-header order and rollback passed.",
         "Interrupted restore, idempotence and preflight guards passed.",
         "34 NOR interruptions recovered and 3 damaged inputs rejected.")
REPLAY = ("", ",resources,logging,diagnostics", ",uart1", ",uart1,resources,logging,diagnostics",
          ",uart1,i2c,spi,pwm,watchdog,adc,resources,logging,diagnostics",
          ",uart2", ",uart2,resources,logging,diagnostics",
          ",uart2,i2c,spi,pwm,watchdog,adc,resources,logging,diagnostics",
          ",uart1,uart2", ",uart1,uart2,i2c,spi,pwm,watchdog,adc,resources,logging,diagnostics",
          ",i2c,spi,pwm,watchdog,adc,resources,logging,diagnostics",
          ",i2c", ",spi", ",pwm", ",watchdog", ",adc", ",i2c,spi,pwm,watchdog,adc")


def exact(actual, expected):
    seen, required = Counter(actual), Counter(expected)
    if not required or seen != required:
        raise ValueError(f"device outcomes differ: missing {list(required-seen)}, unexpected {list(seen-required)}")


def rust(output, cases, deferred=()):
    # Rustdoc line numbers move as documentation changes.
    passed = re.findall(r"^test (.+?) \.\.\. ok$", output, re.M)
    ignored = re.findall(r"^test (.+?) \.\.\. ignored(?:, .*)?$", output, re.M)
    exact((re.sub(r" \(line [0-9]+\)", "", case) for case in passed), cases)
    if Counter(ignored) != Counter(deferred):
        raise ValueError("unexpected set of deferred ARM tests")
    passed_count = ignored_count = 0
    for summary in re.findall(r"^test result: (.*)$", output, re.M):
        counts = re.fullmatch(r"ok\. (\d+) passed; 0 failed; (\d+) ignored; 0 measured; 0 filtered out;(?: .*)?", summary)
        if not counts:
            raise ValueError("failed, filtered or malformed Rust test summary")
        passed_count += int(counts[1])
        ignored_count += int(counts[2])
    if (passed_count, ignored_count) != (len(cases), len(deferred)):
        raise ValueError("incomplete Rust test summary")


def reject_failures(output):
    """Check terminal diagnostics, not test names or expected fault descriptions."""
    plain = re.sub(r"\x1b\[[0-9;]*m", "", output)
    if re.search(r"^\s*(?:(?:FAIL(?:ED)?|FAILURES?)\b|(?:fatal )?error(?:s)?\b|Traceback \(most recent call last\)"
                 r"|test result: FAILED\b|test .+ \.\.\. FAILED\b|thread .+ panicked at\b"
                 r"|(?:\S+ )?(?:bare|freertos) mh1902t-replay:\s*(?:FAIL(?:ED)?|ERROR)\b)",
                 plain, re.M | re.I):
        raise ValueError("conflicting failure diagnostic")


def python_suite(output, cases):
    reject_failures(output)
    if cases == FAULTS:
        # The fault suite emits only verbose unittest rows and one terminal summary.
        lines = [line for line in output.splitlines() if line.strip() and line.strip("-")]
        if (len(lines) != len(cases)+2 or lines[-1] != "OK"
                or not re.fullmatch(rf"Ran {len(cases)} tests in [0-9]+(?:\.[0-9]+)?s", lines[-2])):
            raise ValueError("contradictory fault test output")
    passed = re.findall(r"^(test_\w+) \(([\w.]+)\) \.\.\. ok$", output, re.M)
    exact((case for name, case in passed if case.endswith("."+name)), cases)
    if (len(passed) != len(cases) or len(re.findall(r"^test_", output, re.M)) != len(cases)
            or re.findall(r"^Ran (\d+) tests? in ", output, re.M) != [str(len(cases))]
            or not output.rstrip().endswith("\nOK")):
        raise ValueError("incomplete or skipped Python tests")


def task_probe(output):
    """Require the standalone task model's image and the complete IRQ/timeout replay."""
    image, replay = output.splitlines()
    match = re.fullmatch(r"freertos-task: load=([1-9][0-9]{0,4}) B static=([1-9][0-9]{0,4}) B "
                         r"MSP=2048 B task stacks=2048 B sha256=[0-9a-f]{64}", image)
    # At minimum, 49 vectors, code and a cookie. The two stacks and TCBs,
    # cookie, task argument and IRQ ledger are all inside static RAM.
    if (not match or not 204 <= int(match[1]) <= 65536
            or not 2048 + 2*76 + 3*4 <= int(match[2]) <= 65536 - 2048
            or replay != "PASS freertos-task rollover delay timeout IRQ6 rejected notified"):
        raise ValueError("missing or conflicting standalone FreeRTOS task evidence")


def uart_probe(output):
    """Require one distinct ELF and a complete replay for each independent UART consumer."""
    lines = output.splitlines()
    profiles = ("uart1", "uart2", "dual")
    if len(lines) != 2 * 2 * len(profiles):
        raise ValueError("incomplete or conflicting UART IRQ evidence")
    digests = set()
    for runtime, stacks in (("bare", 0), ("freertos", 2048)):
        for profile in profiles:
            name = f"uart-irq {runtime} {profile}"
            image, replay = lines[:2]
            del lines[:2]
            match = re.fullmatch(rf"{name}: load=([1-9][0-9]{{0,4}}) B static=([1-9][0-9]{{0,4}}) B "
                                 rf"MSP=2048 B task stacks={stacks} B sha256=([0-9a-f]{{64}})", image)
            # Both 8-byte queues per port and (on FreeRTOS) the two TCBs and stacks live in static RAM.
            minimum = (32 if profile == "dual" else 16) + (stacks + 2*76 if stacks else 0)
            if (not match or not 204 <= int(match[1]) <= 65536 or not minimum <= int(match[2]) <= 65536 - 2048
                    or match[3] in digests or replay != f"PASS {name} rx tx masks fault isolated"):
                raise ValueError("missing or conflicting standalone UART IRQ evidence for " + name)
            digests.add(match[3])


def qemu(output):
    # check.py captures the child processes. Any other diagnostics (including
    # wrapper failures without a FAIL prefix) conflict with a successful run.
    image = re.compile(r"(?:sdk-(?:reference|replay)(?:,[a-z0-9]+)* )?(?:bare|freertos) "
                       r"mh1902t-(?:model|reference|replay): load=[0-9]+ B static=[0-9]+ B MSP=[0-9]+ B "
                       r"task stacks=[0-9]+ B sha256=[0-9a-f]{64}")
    starts = []
    profiles = []
    lines = output.splitlines()
    for i, line in enumerate(lines):
        if not line.strip() or image.fullmatch(line):
            continue
        if line.startswith("PASS ") and len(line.split()) >= 2:
            runtime = line.split()[1]
            if line == f"PASS {runtime} 3, corrupted startup data rejected":
                starts.append(runtime)
            elif i and lines[i-1].startswith("sdk-replay") and f" {runtime} mh1902t-replay: " in lines[i-1]:
                profile = lines[i-1].split()[0]
                serial = ", IRQ6 RX/TX" if "uart1" in profile.split(",") else ""
                if "uart2" in profile.split(","):
                    serial += ", IRQ29 RX/TX"
                if line != f"PASS {runtime} reference handoff, IRQ9{serial}, three beats and bad init rejection":
                    raise ValueError("missing or mismatched QEMU interrupt coverage")
                profiles.append((runtime, profile))
            else:
                raise ValueError("invalid QEMU result")
        else:
            raise ValueError("unexpected QEMU diagnostic")
    exact(starts, ("bare", "freertos"))
    exact(profiles, ((r, "sdk-replay"+opts) for r in ("bare", "freertos") for opts in REPLAY))


def flash(output):
    exact(output.splitlines(), FLASH)


# One entry per command, in DEVICE_GROUPS order. Only build and lint commands
# have no test output. Never infer the expected test list from current output.
CHECKS = {
    "admission": ((rust, ADMISSION), None, None, (rust, AB + AB_SIGNED, SIGNED_IMAGES)),
    "roles": ((rust, HOST + PERIPHERAL), (rust, HOST + CENTRAL), None,
              (rust, HOST + CENTRAL + PERIPHERAL + DUAL), None),
    "handoff": ((rust, SWITCH + AB, IMAGES), None, (rust, BOOT + RUNNER),
                (rust, RUNNER + RUNNER_SIGNED), (rust, RUNNER + RUNNER_SIGNED),
                (rust, BOOT + RUNNER + RUNNER_SIGNED + TRACE),
                (rust, BOOT + AB + AB_SIGNED, SIGNED_IMAGES), (rust, BOOT + RADIO), None, None, None),
    "mh1902t": (None, None, (rust, CHIP), (rust, CHIP + EDGES + EXTERNAL_ADC + GPIO + I2C_STEP + PWM2 + QSPI_READ + QSPI_MODEL + QSPI_DISCOVERY + OPTIONS + UART1 + UART2), None, None, None, None,
                None, None, None, None, None, (task_probe,), (uart_probe,), (qemu,), (python_suite, FAULTS)),
    "recovery": ((flash,), (python_suite, RECOVERY)),
}


GATT_FLOOR = 512  # FR8029DP FreeRTOS GATT client fixture only, bytes.


def gatt_replay(statuses, phase, requests, completed_tx, tx_pending, cleared, timing, stack, watermark, live):
    """Check the observed trace independently of the synthetic peer's response code."""
    if statuses != [0, 1, 6] or phase != 4:
        raise ValueError("incomplete GATT terminal state")
    if requests[-4:] != [bytes.fromhex("0a 0c 00"), bytes.fromhex("12 0d 00 01 00"),
                        bytes.fromhex("12 0c 00") + bytes(range(1, 21)), bytes.fromhex("12 0c 00 a1 01")]:
        raise ValueError("wrong GATT read, subscription, write or split echo request")
    if tx_pending or completed_tx != (3, b"\x02\x13") or cleared != bytes(20):
        raise ValueError("missing disconnect or stale GATT request")
    state, limit, polls, gap = timing
    if state != 4 or limit != 1_000_000 or polls <= 10 or not 0 < gap <= limit:
        raise ValueError("invalid BLE service timing")
    # A completely untouched stack or unsampled PSP is not a measurement.
    if not GATT_FLOOR <= min(watermark, live) <= max(watermark, live) < stack:
        raise ValueError(f"invalid GATT stack measurement: {watermark}/{live} B, floor {GATT_FLOOR} B")


def gatt_summary(digest, watermark, live, timing):
    _, limit, polls, gap = timing
    return (f"ELF SHA-256 {digest} · watermark {watermark} B · "
            f"minimum live PSP margin {live} B · floor {GATT_FLOOR} B · "
            f"{polls} polls · maximum service gap {gap}/{limit} µs")
