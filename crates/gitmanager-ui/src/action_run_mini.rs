//! Centered Mini Action Runner window (`action_run_mini`).
//!
//! Spawned via full Mini CLI flags:
//! `gitmanager --mini --panel=action-run --target=path:<repo_path> --target-type=action:<workflow_file> --set-size=560x540 --able-to-maximise=false --spawn-location=center-screen`
//!
//! Dynamically renders every `workflow_dispatch` input argument declared in the
//! workflow YAML (supporting `string`, `boolean`, `choice`, and `environment`
//! inputs) alongside a Branch/Ref selector, then dispatches via `gh workflow run`.

use crate::icons::apply_native_window_icon;
use crate::mini_config::{MiniLaunchConfig, MiniSize, MiniSpawnLocation, MiniTarget, MiniTargetType};
use crate::server::{WorkspaceHandle, WorkspaceStore};
use gitmanager_core::repo_actions::{
	dispatch_workflow, find_workflow_by_file, WorkflowInput, WorkflowSummary,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_kit::component::{
	button::Button,
	h_flex,
	input::{Input, InputState},
	switch::Switch,
	v_flex, ActiveTheme as _, Disableable as _, StyledExt as _,
};
use gpui_kit::{AppContext as _, ParentElement as _, Styled as _, *};
use std::path::PathBuf;

/// Builds the full Mini CLI argument list for spawning the centered Action Runner.
pub fn build_action_run_mini_cli_args(repo_path: &str, workflow_file: &str) -> Vec<String> {
	vec![
		"--mini".to_string(),
		"--panel=action-run".to_string(),
		format!("--target=path:{repo_path}"),
		format!("--target-type=action:{workflow_file}"),
		"--set-size=560x540".to_string(),
		"--able-to-maximise=false".to_string(),
		"--spawn-location=center-screen".to_string(),
	]
}

/// Spawns the centered Mini Action Runner using the full Mini CLI arguments,
/// falling back to opening the centered Mini window in-process if spawning fails.
pub fn launch_action_run_mini(
	repo_path: String,
	workflow_file: String,
	default_branch: String,
	cx: &mut App,
) {
	if let Ok(exe) = std::env::current_exe() {
		let args = build_action_run_mini_cli_args(&repo_path, &workflow_file);
		if std::process::Command::new(&exe).args(&args).spawn().is_ok() {
			return;
		}
	}
	let config = MiniLaunchConfig {
		panel: "action-run".to_string(),
		info: None,
		target: MiniTarget::Path(PathBuf::from(&repo_path)),
		target_type: Some(MiniTargetType::Action(workflow_file.clone())),
		size: MiniSize::Resizable {
			width: 560,
			height: 540,
		},
		able_to_maximise: false,
		spawn_location: MiniSpawnLocation::CenterScreen,
	};
	open_action_run_mini_window(config, Some(default_branch), cx);
}

/// Opens the centered Mini Action Runner window from a parsed `MiniLaunchConfig`.
pub fn open_action_run_mini_window(
	config: MiniLaunchConfig,
	default_branch: Option<String>,
	cx: &mut App,
) {
	let (width, height) = match config.size {
		MiniSize::Fixed { width, height } | MiniSize::Resizable { width, height } => {
			(width as f32, height as f32)
		}
	};
	let repo_path = match &config.target {
		MiniTarget::Path(p) => p.to_string_lossy().to_string(),
		MiniTarget::Repository(r) => r.clone(),
	};
	let workflow_file = match &config.target_type {
		Some(MiniTargetType::Action(wf)) => wf.clone(),
		Some(MiniTargetType::Other { value, .. }) if !value.is_empty() => value.clone(),
		_ => "workflow.yml".to_string(),
	};
	let title = format!("GitManager Mini · Run Action — {workflow_file}");
	let options = WindowOptions {
		window_bounds: Some(WindowBounds::centered(None, size(px(width), px(height)), cx)),
		window_min_size: Some(size(px(460.), px(380.))),
		is_resizable: config.able_to_maximise,
		titlebar: Some(TitlebarOptions {
			title: Some(title.into()),
			..Default::default()
		}),
		app_id: Some("gitmanager-mini-action-run".into()),
		..Default::default()
	};
	gpui_kit::open_window(options, cx, move |window, cx| {
		apply_native_window_icon();
		let view = cx.new(|cx| {
			ActionRunMiniView::new(repo_path, workflow_file, default_branch, window, cx)
		});
		cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
	})
	.detach_and_log_err(cx);
}

enum FieldControl {
	Text(Entity<InputState>),
	Bool(bool),
}

struct InputFieldState {
	spec: WorkflowInput,
	control: FieldControl,
}

/// Interactive Mini window for configuring workflow arguments and dispatching via `gh workflow run`.
pub struct ActionRunMiniView {
	workspace: Entity<WorkspaceStore>,
	repo_path: String,
	workflow_file: String,
	workflow: Option<WorkflowSummary>,
	branch_input: Entity<InputState>,
	fields: Vec<InputFieldState>,
	extra_key_input: Entity<InputState>,
	extra_val_input: Entity<InputState>,
	busy: bool,
	status: Option<String>,
	error: Option<String>,
}

impl ActionRunMiniView {
	pub fn new(
		repo_path: String,
		workflow_file: String,
		default_branch: Option<String>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> Self {
		let workspace = cx.global::<WorkspaceHandle>().0.clone();
		let workflow = find_workflow_by_file(&repo_path, &workflow_file);

		let resolved_branch = default_branch
			.filter(|b| !b.trim().is_empty())
			.or_else(|| detect_current_branch(&repo_path))
			.unwrap_or_else(|| "main".to_string());

		let branch_input = cx.new(|cx| {
			let mut state = InputState::new(window, cx).placeholder("Branch or tag ref (e.g. main)");
			state.set_value(resolved_branch, window, cx);
			state
		});

		let mut fields = Vec::new();
		if let Some(wf) = &workflow {
			for spec in &wf.inputs {
				let control = if spec.input_type.eq_ignore_ascii_case("boolean") {
					let initial = spec
						.default
						.as_deref()
						.map(|d| d.eq_ignore_ascii_case("true"))
						.unwrap_or(false);
					FieldControl::Bool(initial)
				} else {
					let initial = spec
						.default
						.clone()
						.or_else(|| spec.options.first().cloned())
						.unwrap_or_default();
					let placeholder = spec
						.description
						.clone()
						.unwrap_or_else(|| format!("Enter {}", spec.name));
					let entity = cx.new(|cx| {
						let mut state = InputState::new(window, cx).placeholder(placeholder);
						if !initial.is_empty() {
							state.set_value(initial, window, cx);
						}
						state
					});
					FieldControl::Text(entity)
				};
				fields.push(InputFieldState {
					spec: spec.clone(),
					control,
				});
			}
		}

		let extra_key_input =
			cx.new(|cx| InputState::new(window, cx).placeholder("Optional extra key"));
		let extra_val_input =
			cx.new(|cx| InputState::new(window, cx).placeholder("Optional extra value"));

		Self {
			workspace,
			repo_path,
			workflow_file,
			workflow,
			branch_input,
			fields,
			extra_key_input,
			extra_val_input,
			busy: false,
			status: None,
			error: None,
		}
	}

	fn collect_inputs(&self, cx: &App) -> Result<Vec<(String, String)>, String> {
		let mut pairs = Vec::new();
		for field in &self.fields {
			let val = match &field.control {
				FieldControl::Bool(b) => if *b { "true" } else { "false" }.to_string(),
				FieldControl::Text(input) => input.read(cx).value().trim().to_string(),
			};
			if field.spec.required && val.is_empty() {
				return Err(format!("Required argument '{}' cannot be empty.", field.spec.name));
			}
			if !val.is_empty() {
				pairs.push((field.spec.name.clone(), val));
			}
		}
		let extra_key = self.extra_key_input.read(cx).value().trim().to_string();
		let extra_val = self.extra_val_input.read(cx).value().trim().to_string();
		if !extra_key.is_empty() {
			pairs.push((extra_key, extra_val));
		}
		Ok(pairs)
	}

	fn run_workflow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		if self.busy {
			return;
		}
		let inputs = match self.collect_inputs(cx) {
			Ok(pairs) => pairs,
			Err(err) => {
				self.error = Some(err);
				cx.notify();
				return;
			}
		};
		let branch = self.branch_input.read(cx).value().trim().to_string();
		self.busy = true;
		self.error = None;
		self.status = Some(format!("Dispatching {} via gh CLI…", self.workflow_file));
		cx.notify();

		let repo_path = self.repo_path.clone();
		let wf_file = self.workflow_file.clone();
		let workspace = self.workspace.clone();
		let win_handle = window.window_handle();
		cx.spawn(async move |this, cx| {
			let result = cx
				.background_spawn(async move {
					let ref_opt = if branch.is_empty() {
						None
					} else {
						Some(branch.as_str())
					};
					dispatch_workflow(&repo_path, &wf_file, ref_opt, &inputs)
				})
				.await;
			let _ = this.update(cx, |this, cx| {
				this.busy = false;
				match result {
					Ok(msg) => {
						this.status = Some(msg);
						workspace.update(cx, |store, cx| store.refresh(cx));
						let _ = win_handle.update(cx, |_, window, _| {
							window.remove_window();
						});
					}
					Err(err) => {
						this.status = None;
						this.error = Some(err);
					}
				}
				cx.notify();
			});
		})
		.detach();
	}
}

fn detect_current_branch(repo_path: &str) -> Option<String> {
	std::process::Command::new("git")
		.current_dir(repo_path)
		.args(["rev-parse", "--abbrev-ref", "HEAD"])
		.output()
		.ok()
		.filter(|o| o.status.success())
		.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
		.filter(|b| !b.is_empty() && b != "HEAD")
}

impl Render for ActionRunMiniView {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let bg = cx.theme().background;
		let surface = cx.theme().colors.group_box;
		let border = cx.theme().border;
		let muted = cx.theme().muted_foreground;
		let fg = cx.theme().foreground;
		let accent: Hsla = rgb(0xf06d2f).into();
		let err_color = cx.theme().colors.danger_foreground;

		let wf_title = self
			.workflow
			.as_ref()
			.map(|w| w.name.clone())
			.unwrap_or_else(|| self.workflow_file.clone());
		let triggers_label = self
			.workflow
			.as_ref()
			.filter(|w| !w.triggers.is_empty())
			.map(|w| w.triggers.join(", "))
			.unwrap_or_else(|| "workflow_dispatch".to_string());

		let mut body = v_flex()
			.w_full()
			.gap_3()
			.child(
				v_flex()
					.w_full()
					.p_2p5()
					.gap_1p5()
					.bg(surface)
					.border_1()
					.border_color(border)
					.rounded(px(5.))
					.child(
						div()
							.text_xs()
							.font_semibold()
							.text_color(fg)
							.child("Target Branch / Ref"),
					)
					.child(Input::new(&self.branch_input)),
			);

		// Workflow arguments section
		let mut args_box = v_flex()
			.w_full()
			.p_2p5()
			.gap_2p5()
			.bg(surface)
			.border_1()
			.border_color(border)
			.rounded(px(5.))
			.child(
				h_flex()
					.items_center()
					.justify_between()
					.child(
						div()
							.text_xs()
							.font_semibold()
							.text_color(fg)
							.child("Workflow Arguments"),
					)
					.child(
						div()
							.text_xs()
							.text_color(muted)
							.child(format!("{} defined", self.fields.len())),
					),
			);

		if self.fields.is_empty() {
			args_box = args_box.child(
				div()
					.text_xs()
					.text_color(muted)
					.child("No workflow_dispatch inputs declared in YAML. You can still pass an optional extra -f key=value argument below."),
			);
		} else {
			for idx in 0..self.fields.len() {
				let spec = self.fields[idx].spec.clone();
				let mut header = h_flex()
					.items_center()
					.justify_between()
					.gap_2()
					.child(
						h_flex()
							.items_center()
							.gap_1p5()
							.child(div().text_xs().font_semibold().text_color(fg).child(spec.name.clone()))
							.child(
								div()
									.text_xs()
									.text_color(if spec.required { accent } else { muted })
									.child(if spec.required {
										format!("* required · {}", spec.input_type)
									} else {
										spec.input_type.clone()
									}),
							),
					);
				if let Some(def) = &spec.default {
					header = header.child(
						div()
							.text_xs()
							.text_color(muted)
							.child(format!("default: {def}")),
					);
				}

				let mut field_col = v_flex()
					.w_full()
					.pt_2()
					.border_t_1()
					.border_color(border)
					.gap_1()
					.child(header);

				if let Some(desc) = &spec.description {
					field_col = field_col.child(div().text_xs().text_color(muted).child(desc.clone()));
				}

				match &self.fields[idx].control {
					FieldControl::Bool(checked) => {
						let is_checked = *checked;
						field_col = field_col.child(
							h_flex()
								.items_center()
								.justify_between()
								.child(
									div()
										.text_xs()
										.text_color(muted)
										.child(if is_checked { "true" } else { "false" }),
								)
								.child(
									Switch::new(("wf-bool-input", idx as u64))
										.checked(is_checked)
										.on_click(cx.listener(move |this, next: &bool, _, cx| {
											if let Some(f) = this.fields.get_mut(idx) {
												f.control = FieldControl::Bool(*next);
											}
											cx.notify();
										})),
								),
						);
					}
					FieldControl::Text(input_entity) => {
						if !spec.options.is_empty() {
							let mut choices = h_flex().flex_wrap().gap_1p5();
							for (opt_i, opt) in spec.options.iter().enumerate() {
								let opt_val = opt.clone();
								let target_input = input_entity.clone();
								choices = choices.child(
									Button::new(("wf-choice", (idx as u64) * 100 + opt_i as u64))
										.label(opt_val.clone())
										.on_click(cx.listener(move |_, _, window, cx| {
											target_input.update(cx, |state, cx| {
												state.set_value(opt_val.clone(), window, cx);
											});
										})),
								);
							}
							field_col = field_col.child(choices);
						}
						field_col = field_col.child(Input::new(input_entity));
					}
				}
				args_box = args_box.child(field_col);
			}
		}

		// Optional extra -f key=value row
		args_box = args_box.child(
			v_flex()
				.w_full()
				.pt_2()
				.border_t_1()
				.border_color(border)
				.gap_1()
				.child(
					div()
						.text_xs()
						.font_semibold()
						.text_color(muted)
						.child("Extra Argument (-f key=value)"),
				)
				.child(
					h_flex()
						.w_full()
						.gap_2()
						.child(div().flex_1().child(Input::new(&self.extra_key_input)))
						.child(div().flex_1().child(Input::new(&self.extra_val_input))),
				),
		);

		body = body.child(args_box);

		if let Some(status) = &self.status {
			body = body.child(div().text_xs().text_color(accent).child(status.clone()));
		}
		if let Some(err) = &self.error {
			body = body.child(div().text_xs().text_color(err_color).child(err.clone()));
		}

		let win_handle = window.window_handle();
		v_flex()
			.size_full()
			.bg(bg)
			.text_color(fg)
			.p_4()
			.gap_3()
			.child(
				v_flex()
					.gap_0p5()
					.pb_2()
					.border_b_1()
					.border_color(border)
					.child(div().text_sm().font_semibold().child(wf_title))
					.child(
						div()
							.text_xs()
							.text_color(muted)
							.child(format!(".github/workflows/{} · triggers: {triggers_label}", self.workflow_file)),
					),
			)
			.child(div().flex_1().min_h_0().overflow_y_scrollbar().child(body))
			.child(
				h_flex()
					.w_full()
					.pt_2()
					.border_t_1()
					.border_color(border)
					.items_center()
					.justify_between()
					.gap_2()
					.child(
						div()
							.text_xs()
							.text_color(muted)
							.child(format!("gh workflow run {}", self.workflow_file)),
					)
					.child(
						h_flex()
							.items_center()
							.gap_2()
							.child(
								Button::new("action-mini-cancel")
									.label("Cancel")
									.disabled(self.busy)
									.on_click(cx.listener(move |_, _, _, cx| {
										let _ = win_handle.update(cx, |_, window, _| {
											window.remove_window();
										});
									})),
							)
							.child(
								Button::new("action-mini-dispatch")
									.label(if self.busy { "Dispatching…" } else { "Run Workflow" })
									.disabled(self.busy)
									.on_click(cx.listener(|this, _, window, cx| {
										this.run_workflow(window, cx);
									})),
							),
					),
			)
	}
}
