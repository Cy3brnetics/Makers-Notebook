//! # mn-loop
//!
//! A deterministic orchestration engine that drives a small model through
//! short, verifiable steps. The code, not the model, carries state between
//! steps; every model call has one job and a constrained, checked output.
//!
//! - [`objective`]: model-independent step contracts ([`Objective`]) and how
//!   they are delivered to a given model ([`delivery_for`]).
//! - [`kernel`]: the loop kernel ([`Kernel`], [`Runner`]): phase machine, hard
//!   limits, journal (checkpoint/resume by replay), loop and progress detection.
//! - [`strategy`]: scaffolding strategies and the selection policy.
//! - [`recipes`]: task pipelines ([`Job`]) and [`objective_for`].
//! - [`sweep`]: "find one small thing, fix it, verify, repeat" and the
//!   local-then-paid [`Pipeline`] (data model, finders, report).
//! - [`report`]: [`transcript_markdown`] and [`explain`].
//! - [`testing`]: [`testing::ScriptedModel`], [`testing::FakeTools`].
//!
//! No network, no async, no model calls of its own: the model sits behind
//! [`Model`], the tools behind [`Tools`].

pub mod detect;
pub mod kernel;
pub mod model;
pub mod objective;
pub mod recipes;
pub mod report;
pub mod rubric;
pub mod run;
pub mod strategy;
pub mod sweep;
pub mod testing;
pub mod tools;
pub mod util;
pub mod vote;

pub use kernel::{Clock, Halt, Kernel, Runner, SolveOpts, SystemClock};
pub use model::{ChatRole, Escalator, Model, ModelProfile, Msg, StepReply, StepRequest, StepRole, Tier};
pub use objective::{delivery_for, render, Acceptance, Addon, Delivery, Inputs, Objective, ObjectiveId, OutputSpec, Prompt};
pub use recipes::{objective_for, Job, RecipeKind};
pub use report::{explain, transcript_markdown};
pub use rubric::TaskKind;
pub use run::{Event, Limits, Outcome, PaidBudget, Phase, Pricing, Run, Stop, StopReason, Usage};
pub use strategy::Strategy;
pub use sweep::{CleanupOpts, Finding, FinderKind, Issue, Pipeline, Privacy, Quality, Scope, SweepOpts, SweepReport, SweepStop};
pub use tools::{Cap, ToolBrief, ToolOutcome, Tools};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_sweep;
