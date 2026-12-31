//! The instance handle's calls into a plugin's tools: input, picks, gizmo
//! moves, commands, options and hits, each made on the plugin's thread and
//! answered a frame or more later.

use std::sync::Weak;

use gw_plugin_api::glam::Vec3;
use gw_plugin_api::gw_core::{Base, Document};

use super::{CallError, Instance, NO_TOOLS, On, Running, ToolCall, discard, lending, marks_of};
use crate::allowing_tool;
use crate::answer::{Caller, Pending, Reply};
use crate::bindings::exports::gausswerk::plugin::tools;
use crate::bindings::gausswerk::plugin::viewport::InputKind;
use crate::engine::{Resource, Store};
use crate::host::{LentDocument, State};
use crate::registry::{Command, ToolSpec};
use crate::viewport::{Camera, InputEvent};
use crate::widget::Event;

impl Instance {
    /// Makes tool `tool`'s call (`call`: `input`, `picked`,
    /// `gizmo-moved`, `command` or `set-option`), lending what `lend`
    /// puts in the store, with the store told whether its gizmo is being
    /// `dragged`. One that fails is dropped whole, with all it asked for; a
    /// `one_step` one's edits are one undo step named `name`. One that asks
    /// for a redraw has its marks, as `camera` sees the scene, asked for
    /// at once, in the same turn, so they're drawn with what it did rather
    /// than a frame later (a brush's circle would trail the pointer); if
    /// they fail, so does the call.
    fn ask_tool(
        &self,
        tool: String,
        camera: Option<Camera>,
        dragged: bool,
        one_step: Option<String>,
        lend: impl FnOnce(&mut State) + Send + 'static,
        call: Box<ToolCall>,
    ) -> Pending<crate::tool::ToolAnswer> {
        let f = move |running: &mut Running, doc| {
            let Running { store, tools, .. } = running;
            let tools = tools.as_ref().expect(NO_TOOLS);
            store.data_mut().tool.gizmo_dragged = dragged;
            let lend = |state: &mut State| {
                lend(state);
                state.edit.may_preview = true;
            };
            let response = lending(store, lend, |store| {
                allowing_tool(store, |store| call(store, tools, doc))
            })?;
            if let Err(e) = response {
                discard(store);
                return Ok(Err(e));
            }
            let mut asked = crate::tool::take(store);
            let mut marks = None;
            if asked.redraw
                && let Some(camera) = camera
            {
                asked.redraw = false;
                match marks_of(store, tools, &tool, camera, Resource::new_borrow(0))? {
                    Ok(drawn) => marks = drawn,
                    Err(e) => {
                        discard(store);
                        return Ok(Err(e));
                    }
                }
            }
            let mut reply = Reply::take(crate::host::base()?, store);
            if let Some(name) = one_step {
                reply.one_step(&name);
            }
            Ok(Ok(crate::tool::ToolReply {
                marks,
                asked,
                reply,
            }))
        };
        self.ask_tool_call(f)
    }

    /// Makes `f`, one of a tool's calls on the document, whose answer is to
    /// come.
    fn ask_tool_call(
        &self,
        f: impl FnOnce(
            &mut Running,
            Resource<LentDocument>,
        ) -> crate::engine::Result<crate::tool::ToolAnswer>
        + Send
        + 'static,
    ) -> Pending<crate::tool::ToolAnswer> {
        let (deliver, pending) = crate::answer::pending();
        let deliver = move |answer: Result<crate::tool::ToolAnswer, CallError>| {
            deliver(answer.unwrap_or_else(|e| Err(e.to_string())))
        };
        self.call(On::Document, f, deliver);
        pending
    }

    /// Tool `tool`'s marks, as `camera` sees the scene: an answer with
    /// nothing else in it, or none in place of the marks to keep those
    /// drawn. Nothing can be asked of the app: it runs outside
    /// [`allowing`](crate::allowing).
    pub(crate) fn ask_marks(
        &self,
        tool: &str,
        camera: Camera,
        doc: &Document,
    ) -> Pending<crate::tool::ToolAnswer> {
        let base = Base::of(doc);
        let tool = tool.to_owned();
        let f = move |running: &mut Running, doc| {
            let Running { store, tools, .. } = running;
            let tools = tools.as_ref().expect(NO_TOOLS);
            let marks = marks_of(store, tools, &tool, camera, doc)?;
            Ok(marks.map(|marks| crate::tool::ToolReply {
                marks,
                asked: crate::tool::Asked::default(),
                reply: Reply::take(base, store),
            }))
        };
        self.ask_tool_call(f)
    }

    /// What tool `tool` does about `input`. A press, release or key counts
    /// as a change (for panels' views and its options); moves don't.
    pub(crate) fn ask_input(
        &self,
        tool: &str,
        input: InputEvent,
        dragged: bool,
    ) -> Pending<crate::tool::ToolAnswer> {
        if !matches!(
            input.kind,
            InputKind::Hover | InputKind::Drag | InputKind::Leave
        ) {
            self.changed();
        }
        let (tool, camera) = (tool.to_owned(), input.camera.clone());
        let id = tool.clone();
        let call = move |store: &mut Store<State>, tools: &tools::Guest, doc| {
            crate::engine::now(tools.call_input(store, &id, Resource::new_borrow(0), doc))
        };
        self.ask_tool(
            tool,
            Some(camera),
            dragged,
            None,
            move |state| state.view.input = Some(input),
            Box::new(call),
        )
    }

    /// What tool `tool` does about a surface point it asked for. A change
    /// if the call that asked for it was one (a click's pick), not if it
    /// was a move: a tool following the pointer asks at every move.
    pub(crate) fn ask_picked(
        &self,
        tool: &str,
        pick: (crate::tool::PickRequest, Option<Vec3>),
        camera: Option<Camera>,
        dragged: bool,
    ) -> Pending<crate::tool::ToolAnswer> {
        if pick.0.change {
            self.changed();
        }
        let tool = tool.to_owned();
        let id = tool.clone();
        let call = move |store: &mut Store<State>, tools: &tools::Guest, doc| {
            crate::engine::now(tools.call_picked(store, &id, Resource::new_borrow(0), doc))
        };
        let lent = camera.clone();
        self.ask_tool(
            tool,
            camera,
            dragged,
            None,
            move |state| {
                state.tool.pick = Some(pick);
                state.tool.pick_camera = lent;
            },
            Box::new(call),
        )
    }

    /// What tool `tool` does about `drag`, a drag of its gizmo. The end of one counts as a change, as a release
    /// does.
    pub(crate) fn ask_gizmo_moved(
        &self,
        tool: &str,
        drag: crate::gizmo::Moved,
        camera: Option<Camera>,
        dragged: bool,
    ) -> Pending<crate::tool::ToolAnswer> {
        if drag.done {
            self.changed();
        }
        let tool = tool.to_owned();
        let id = tool.clone();
        let call = move |store: &mut Store<State>, tools: &tools::Guest, doc| {
            crate::engine::now(tools.call_gizmo_moved(store, &id, Resource::new_borrow(0), doc))
        };
        self.ask_tool(
            tool,
            camera,
            dragged,
            None,
            move |state| state.tool.drag = Some(drag),
            Box::new(call),
        )
    }

    /// What tool `spec` does about `command`, one it takes: a change, its
    /// edits one undo step named after the tool.
    pub(crate) fn ask_command(
        &self,
        spec: &ToolSpec,
        command: Command,
        camera: Option<Camera>,
        dragged: bool,
    ) -> Pending<crate::tool::ToolAnswer> {
        self.changed();
        let id = spec.id.clone();
        let call = move |store: &mut Store<State>, tools: &tools::Guest, doc| {
            crate::requests::by_the_user(store, |store| {
                crate::engine::now(tools.call_command(store, &id, command.name(), doc))
            })
        };
        let name = Some(spec.name.clone());
        let call = Box::new(call);
        self.ask_tool(spec.id.clone(), camera, dragged, name, |_| {}, call)
    }

    /// What tool `tool` does about a change to one of its options: a
    /// change.
    pub(crate) fn ask_set_option(
        &self,
        tool: &str,
        event: Event,
        camera: Option<Camera>,
        dragged: bool,
    ) -> Pending<crate::tool::ToolAnswer> {
        self.changed();
        let tool = tool.to_owned();
        let id = tool.clone();
        let call = move |store: &mut Store<State>, tools: &tools::Guest, doc| {
            crate::requests::by_the_user(store, |store| {
                let event = Resource::new_borrow(0);
                crate::engine::now(tools.call_set_option(store, &id, event, doc))
            })
        };
        self.ask_tool(
            tool,
            camera,
            dragged,
            None,
            move |state| state.ui.lend(Some(event)),
            Box::new(call),
        )
    }

    /// Hands tool `tool`, `from`, a stroke's hits; the frame hook makes what
    /// it asks for, as one undo step. What's returned can be upgraded until
    /// then.
    pub(crate) fn ask_hits(&self, from: &Caller, tool: &str, hits: crate::tool::Hits) -> Weak<()> {
        self.changed();
        let tool = tool.to_owned();
        let call = move |running: &mut Running, doc| {
            let Running { store, tools, .. } = running;
            let tools = tools.as_ref().expect(NO_TOOLS);
            let done = lending(
                store,
                |state| state.tool.hits = Some(hits),
                |store| {
                    crate::edit::allowing(store, |store| {
                        crate::app_control::allowing(store, |store| {
                            let hits = Resource::new_borrow(0);
                            crate::engine::now(tools.call_hits(store, &tool, hits, doc))
                        })
                    })
                },
            )?;
            let base = crate::host::base()?;
            Ok(done.map(|()| Reply {
                actions: crate::edit::take_actions(store),
                edits: crate::edit::take(store),
                preview: None,
                job: None,
                requests: crate::app_control::take(store),
                asks: Vec::new(),
                base,
            }))
        };
        let (deliver, until_done) = self.answers.deliver_hits(from);
        let deliver = move |reply: Result<Result<Reply, String>, CallError>| {
            deliver(reply.and_then(|r| r.map_err(CallError::Plugin)))
        };
        self.call(On::Document, call, deliver);
        until_done
    }
}
