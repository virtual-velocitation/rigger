//! The root package's integration tests as ONE test executable. Each former suite is a module
//! resolved at `tests/<name>.rs`; the suites that mutate process-global state keep their own
//! executables (see the `[[test]]` entries in Cargo.toml).

mod common;

#[path = "common/audit_record.rs"]
mod audit_record;
#[path = "common/console_page.rs"]
mod console_page;
#[path = "common/layer_cli.rs"]
mod layer_cli;
#[path = "common/real_driver_spy.rs"]
mod real_driver_spy;
#[path = "common/real_gate_run.rs"]
mod real_gate_run;
#[path = "common/retired_feature.rs"]
mod retired_feature;
#[path = "common/served_asset.rs"]
mod served_asset;
#[path = "common/source_audit.rs"]
mod source_audit;
#[path = "common/store_courier.rs"]
mod store_courier;
#[path = "common/symbol_index.rs"]
mod symbol_index;
#[path = "common/vm_harness.rs"]
mod vm_harness;

mod a_module_row_reaches_its_file_periphery;
mod adaptive_labels_periphery;
mod adoption_keys_on_criterion_periphery;
mod agent_fallback_model_config_periphery;
mod architecture_current_surface;
mod architecture_integrity;
mod archive_episodes_periphery;
mod batched_fold_cadence;
mod build_watch_paths;
#[cfg(feature = "symbols")]
mod call_lands_on_its_one_same_file_candidate_periphery;
mod calls_down_execution_path_periphery;
mod canary_false_positives_periphery;
mod canary_findings_volume_periphery;
mod canary_item_sharding_jobs_cap_periphery;
mod canary_lens_fanout_periphery;
mod canary_model_drift_periphery;
mod canary_progress_hook_periphery;
mod canary_tolerant_attribution_periphery;
mod canary_unattributed_rejects_periphery;
mod cause_wire_periphery;
#[cfg(feature = "symbols")]
mod change_path_revert_periphery;
// Unix only: its fixture bin is symlinks ([`common::cli::ambient_tools_bin`]).
#[cfg(unix)]
mod checkin_mutation_diff_base_periphery;
mod checkpoint_commit_hook_bypass_periphery;
#[cfg(target_os = "linux")]
mod child_tree;
mod ci_lanes;
mod claude_code_spawn_config_periphery;
mod cli;
mod closing_account_periphery;
mod code_entity_test_exclusion_periphery;
mod code_lens_map_real_store_periphery;
mod code_lens_overview_collapse_viz;
mod code_lens_view_periphery;
#[cfg(feature = "symbols")]
mod code_store_writers_periphery;
#[cfg(feature = "symbols")]
mod combined_lookup_periphery;
mod community_detection_cli;
#[cfg(feature = "symbols")]
mod community_detection_pass;
#[cfg(feature = "symbols")]
mod community_resolution_knob;
mod compaction_generations_periphery;
mod compiler_pass_stage1_audit;
mod concepts_derivation_cli;
mod concepts_labels_membership;
mod concepts_lens_view_periphery;
mod concepts_shared_assembly;
mod confidence_tier_blast_radius;
mod config_unknown_key_dotted_path_periphery;
mod console_agents_periphery;
mod console_fleet_list_periphery;
mod console_groups_periphery;
mod console_map_explore_rail_wire_shape_periphery;
mod console_map_frame_wire_shape_periphery;
mod console_map_kind_colour_periphery;
mod console_map_legend_wire_shape_periphery;
mod console_memory_periphery;
mod console_needs_you_periphery;
mod console_owed_list_periphery;
mod console_palette_periphery;
mod console_part_periphery;
mod console_part_records_periphery;
mod console_position_model_periphery;
mod console_record_periphery;
mod console_run_account_periphery;
mod console_run_feed_periphery;
mod console_run_opens_periphery;
mod console_run_story_periphery;
mod console_runs_list_periphery;
mod console_saved_copy_periphery;
mod console_saved_understanding_periphery;
mod console_shell_periphery;
mod console_status_periphery;
mod console_system_line_periphery;
mod console_theater_periphery;
mod console_views_periphery;
mod console_wasm_build_periphery;
mod console_words_periphery;
mod contains_is_structure_periphery;
mod core_lane_purity_audit;
mod criteria_delivery_periphery;
mod criteria_extraction_periphery;
mod critique_method_persona_periphery;
mod csharp_definitions_are_nodes_periphery;
#[cfg(feature = "symbols")]
mod csharp_staged_mentions_land_periphery;
mod dash_calls_render_viz;
mod dash_calls_route_periphery;
mod dash_cluster_detail_drill;
mod dash_console_wasm_route_periphery;
mod dash_decisions_progressive_disclosure;
mod dash_exploration_route_client_contract;
mod dash_graph_exploration_fold;
mod dash_graph_exploration_overview;
mod dash_graph_exploration_viz;
mod dash_kg_graph_route;
mod dash_ownership_audit;
mod dash_release_ready;
mod dash_run_tree_spine;
mod dash_whole_projection_reach;
mod data_member_is_no_call_target_periphery;
#[cfg(all(unix, feature = "symbols"))]
mod declared_extractor_grounds_its_language_periphery;
mod dedup_seeding_periphery;
mod derived_append_refusal_periphery;
mod derived_types_refused_periphery;
mod design_intent_events;
#[cfg(unix)]
mod dir_text_listing_periphery;
#[cfg(feature = "symbols")]
mod doc_spans_reach_the_code_store_periphery;
mod edge_side_binds_the_leaf_periphery;
mod episodes_archived_periphery;
mod escalation_resume_periphery;
mod evaluate_archived_run_periphery;
mod event_classes_are_one_table;
mod event_classes_periphery;
mod explorer_opening_view;
mod explorer_test_marker_viz;
mod extraction_bytes_forms_periphery;
mod fanout_gate_inheritance_periphery;
mod fanout_template_needs_and_stage_retries_periphery;
mod file_half_is_one_read_periphery;
mod files_lens_directory_hulls_viz;
mod files_lens_view_periphery;
mod gate_verb_periphery;
mod git_command_audit;
mod git_wording_audit;
mod gitsemver_derivation;
mod gitsemver_path_inclusion_accounting_periphery;
mod gitsemver_worktree_periphery;
mod go_definitions_are_nodes_periphery;
#[cfg(feature = "symbols")]
mod go_field_use_lands_periphery;
mod graph_additive_indexes_persist;
mod graph_around_governance_boundaries;
#[cfg(feature = "symbols")]
mod graph_build_retires_deleted_files_periphery;
mod graph_click_to_seed_repoint;
mod graph_collision_body_and_tiebreak;
mod graph_denoise_content_survives;
mod graph_denoise_target_project;
mod graph_density_spread_floor_and_centring;
mod graph_fold_dedup_live_edge;
mod graph_fold_dedup_live_only_scoping;
#[cfg(feature = "symbols")]
mod graph_honesty_label_cli;
mod graph_query_engine_relocation_periphery;
mod graph_read_git_calls;
mod graph_rebuild_collapses_dupes;
mod graph_seeds_repoint_denoise;
mod graph_show_periphery;
mod graph_show_staleness;
#[cfg(feature = "symbols")]
mod graph_show_surface;
mod grep_fallback_metric_periphery;
mod grounder_name_contract;
mod halted_spawn_wip_recovery_periphery;
mod handbook_grounder_accuracy;
mod heartbeat_write_read_agree_periphery;
mod hermetic_git_runner_wiring_periphery;
mod hermetic_test_git_audit;
mod init_setup_unknown_key_agent_fleet_periphery;
mod init_template_sets_periphery;
mod integrate_conflict_merge_periphery;
mod js_ts_definitions_are_nodes_periphery;
#[cfg(feature = "symbols")]
mod js_ts_staged_mentions_land_periphery;
mod keep_awake_adapters_cargo_boundary;
mod kurrentdb_always_available;
mod kurrentdb_contract_test_surface;
mod land_refused_names_its_paths_periphery;
mod leaf_keys_resolution_periphery;
mod max_parallel_units_wave_width_periphery;
mod messages_between_clones_periphery;
mod metadata_card_handoff_viz;
mod metadata_card_periphery;
mod model_pinning_periphery;
mod mutation_runner_pdeathsig_periphery;
mod name_filter_drops_a_nameless_definition_periphery;
mod named_record_periphery;
mod near_folds_qualified_callers_periphery;
mod new_run_critique_refusal_periphery;
mod no_os_kill_audit;
// Unix only: it pins the unix signal helpers.
#[cfg(unix)]
mod no_os_kill_test_helper_periphery;
mod obligation_bound_periphery;
mod obligation_emit_periphery;
mod obligation_fold_periphery;
mod obligation_writer_periphery;
mod one_path_is_one_event_periphery;
mod one_shot_reads_periphery;
mod os_home_boundary;
mod os_process_boundary;
mod os_shell_boundary;
mod parallel_ordered_emit;
mod piece_account_periphery;
mod plan_critique_spec_defect_stop_periphery;
mod plan_stage_commit_landing_periphery;
mod postmerge_gate_error_cleanup_periphery;
mod postmerge_gate_modified_file_periphery;
mod principle_gates_wiring;
mod product_binary_location;
mod projections_stay_local;
mod prompt_surface_sweep;
mod proof_lands_on_the_card_periphery;
mod proof_row_renders_on_the_card;
mod published_content_key_split_periphery;
mod python_definitions_are_nodes_periphery;
#[cfg(feature = "symbols")]
mod python_staged_mentions_land_periphery;
mod question_record_periphery;
mod rationale_overlay_data;
mod rationale_overlay_seam;
mod readable_graph_adaptive_labels;
mod readable_graph_density_scaled_spacing;
mod readable_graph_layout_separation;
mod readme_retirement_rationale;
mod reap_before_removal_audit;
mod reap_before_removal_periphery;
mod reclaim_space_periphery;
mod record_moves_onto_a_server_periphery;
mod record_refold_periphery;
mod reference_caller_is_its_function_periphery;
mod references_are_extracted_and_isolated_periphery;
mod regate_landed_on_resume_periphery;
mod registry_periphery;
mod relocated_worktree_store_resolution_periphery;
mod replan_episode_identity;
mod repository_discovery_audit;
mod reset_build_cache_periphery;
mod reset_derived_compaction;
mod reset_derived_compaction_periphery;
mod reset_derived_live_writer_guard_periphery;
mod reset_derived_migration_periphery;
mod reset_menu;
mod reset_menu_identity_migration_periphery;
mod reset_runs_closes_landed_run_periphery;
// Unix only: one of its two clones reaches the record by a symlink made by std's unix call.
#[cfg(unix)]
mod reset_two_clones_periphery;
mod revert_on_base_hook_bypass_periphery;
mod review_roles_run_without_the_advisor_periphery;
mod review_round_lenses_only_log_derived_resume_periphery;
mod review_round_no_adjudicator_residue_periphery;
mod review_round_non_ancestor_residue_names_true_diff_periphery;
mod review_round_speculation_winner_merge_round_start_sha_periphery;
mod review_round_speculation_winner_no_merge_round_start_sha_periphery;
mod review_steps_periphery;
mod rigger_run_base_gate_env_periphery;
mod run_boundary_lookup_periphery;
mod run_branch_move_repin_periphery;
mod run_hold_periphery;
mod run_landing_periphery;
mod run_root_resolution_periphery;
mod run_scoping_survives_periphery;
// Unix only: its fake agent's arms are shell.
#[cfg(unix)]
mod run_stamp_periphery;
mod run_workflow_record_periphery;
mod rust_definitions_are_nodes_periphery;
mod scaffold_grounder_resolves;
mod scratch_workdir_config;
mod scratch_workdir_isolation_leak_guard_periphery;
#[cfg(feature = "symbols")]
mod settled_code_half_periphery;
mod several_narrowed_candidates_never_prefer_their_file_periphery;
mod shared_node_takes_one_kind_periphery;
mod spawn_recorded_lenient_periphery;
mod spawn_scratch_reap_authorized_root_periphery;
mod spawn_timing_periphery;
mod spec_critique_periphery;
mod spec_lint;
mod speculation_record_keys_periphery;
mod statusline_command_periphery;
mod stderr_whole_line_audit;
mod step_sheds_the_freshen;
mod stop_failure_hook_periphery;
mod stop_hook_periphery;
mod store_append_order_periphery;
mod store_config;
mod store_content_identity_periphery;
mod store_flag_precedence;
mod store_precedence;
mod store_readers_root_periphery;
mod store_resolution;
mod store_resolution_cli;
mod store_secrets;
mod store_secrets_periphery;
mod store_topology_periphery;
mod store_writers_root_periphery;
mod subject_lens_defined_cells;
mod subject_lens_defined_cells_contract;
mod subject_lens_overlay_client_arms;
mod subject_lens_overlay_served_page;
mod subject_lens_overlay_serving_seam;
mod subject_lens_reprojection_contract;
mod subject_lens_reprojection_periphery;
mod subject_view_memory_rail_client;
mod subject_view_memory_rail_contract;
mod symbol_ref_caller_attribution;
mod symbols_feature_retired;
mod telling_periphery;
mod test_cache_home_reclaimed_periphery;
mod test_files_are_declared;
mod the_new_tags_resolve_as_references_periphery;
mod turbovec_retired;
mod turbovec_retired_cargo_boundary;
mod ungated_fanout_template_wiring_periphery;
mod unified_traversal_grounding;
mod validate_advisories;
mod validate_behind_the_tree_periphery;
mod validate_footprint_default_scratch_root_periphery;
mod watchdog_cli_periphery;
mod workflow_declares_extractors_periphery;
mod workflow_definition_and_js_constants_periphery;
mod working_directory_audit;
mod worktree_create_heal_lock_boundary_periphery;
mod worktree_liveness_fence_periphery;
#[cfg(feature = "symbols")]
mod worktree_overlay_equivalence;
mod worktree_remove_relocated_scratch_base_guard_periphery;
