use crate::{
    app::{
        components::{
            block_plugin_id,
            bouquet_editor::TargetBouquetView,
            can_connect, map_sources_to_playlist_rows, plugin_block_label, plugin_issue_text, plugin_ref_issue,
            source_editor::{
                layout::{layout, plugin_tile_origin},
                SourceMixerPanel,
            },
            use_plugin_ui, Block, BlockFormToken, BlockId, BlockInstance, BlockSpec, BlockType, BlockView, Connection,
            EditMode, InputRow, MixerCheckoutSelection, PluginTileView, PortStatus, SourceEditorContext,
            SourceEditorForm, SourceEditorSidebar, TextButton, BLOCK_HEADER_HEIGHT, BLOCK_HEIGHT, BLOCK_PORT_HEIGHT,
            BLOCK_WIDTH,
        },
        ConfigContext,
    },
    hooks::{is_text_input_focused, use_key_down, use_service_context, use_unsaved_changes_guard},
    i18n::use_translation,
    model::DialogResult,
    services::DialogService,
};
use gloo_timers::callback::Timeout;
use shared::{
    model::{
        permission::Permission, AppConfigDto, ConfigInputDto, ConfigProviderDto, ConfigSourceDto, ConfigTargetDto,
        HdHomeRunTargetOutputDto, InputType, M3uTargetOutputDto, MixerDto, MixerInputRefDto, PluginSlotDto,
        PluginTargetOutputDto, SourcesConfigDto, StrmTargetOutputDto, TargetOutputDto, XtreamTargetOutputDto,
    },
    utils::{generate_random_string, BATCH_SCHEME_PREFIX},
};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};
use wasm_bindgen::{prelude::Closure, JsCast};
use web_sys::{window, Element, Event, HtmlElement, KeyboardEvent, MouseEvent, TouchEvent, WheelEvent};
use yew::{platform::spawn_local, prelude::*};

const PENDING_LINE: &str = "pending-line";
const SELECTION_RECT: &str = "selection-rect";

const BLOCK_MIDDLE_Y: f32 = (BLOCK_HEIGHT + BLOCK_HEADER_HEIGHT + BLOCK_PORT_HEIGHT) / 2.0;
const PORT_SNAP_THRESHOLD: f32 = 100.0;
const CLONE_OFFSET: f32 = 30.0;
const MIN_ZOOM_FACTOR: f32 = 0.5;
const MAX_ZOOM_FACTOR: f32 = 1.0;
const ZOOM_INDICATOR_TIMEOUT_MS: u32 = 900;

const LABEL_SOURCE_EDITOR: &str = "LABEL.SOURCE_EDITOR";
const LABEL_SAVE: &str = "LABEL.SAVE";

type Position = (f32, f32);
type MoveBlockParams = (f32, f32, Position, Vec<(BlockId, Position)>);
type BlockCreatePosition = (BlockSpec, Position);

#[derive(Properties, Clone, PartialEq)]
pub struct SourceEditorProps {
    #[prop_or_default]
    pub on_sources_change: Option<Callback<Result<SourcesConfigDto, String>>>,
    #[prop_or(true)]
    pub show_save_button: bool,
}

#[derive(Clone, PartialEq)]
struct DragState {
    block_id: Option<BlockId>,
    drag_offset: Position,
    sidebar_drag_offset: Position,
    dragging_group: HashSet<BlockId>,
}

impl Default for DragState {
    fn default() -> Self {
        Self {
            block_id: None,
            drag_offset: (0.0f32, 0.0f32),
            dragging_group: HashSet::<BlockId>::new(),
            sidebar_drag_offset: (0.0f32, 0.0f32),
        }
    }
}

impl DragState {
    pub fn with_drag_block_offset(&mut self, block_id: BlockId, drag_offset: Position) {
        self.block_id = Some(block_id);
        self.drag_offset = (drag_offset.0, drag_offset.1);
    }

    pub(crate) fn reset_dragging(&mut self) {
        self.block_id = None;
        self.drag_offset = (0.0f32, 0.0f32);
        self.dragging_group.clear();
        self.sidebar_drag_offset = (0.0f32, 0.0f32);
    }
}

#[derive(Clone, PartialEq)]
struct SelectionState {
    is_selecting: bool,
    select_rect_elem: Option<Element>,
    selection_rect: Option<(f32, f32, f32, f32)>, // x,y,w,h relative to canva;
    selection_start: Position,
    selected_blocks: HashSet<BlockId>,
    group_initial_positions: Vec<(BlockId, Position)>,
    group_anchor_mouse: Position,
}

impl Default for SelectionState {
    fn default() -> Self {
        Self {
            is_selecting: false,
            select_rect_elem: None,
            selection_rect: None,
            selection_start: (0.0f32, 0.0f32),
            selected_blocks: HashSet::<BlockId>::new(),
            group_initial_positions: Vec::<(BlockId, Position)>::new(),
            group_anchor_mouse: (0.0f32, 0.0f32),
        }
    }
}

impl SelectionState {
    pub fn reset_selection(&mut self) {
        self.is_selecting = false;
        if let Some(rect) = &self.select_rect_elem {
            let _ = hide_selection_rect(rect);
        }
        self.selection_rect = None;
        self.selection_start = (0.0f32, 0.0f32);
        self.selected_blocks.clear();
        self.group_initial_positions.clear();
        self.group_anchor_mouse = (0.0f32, 0.0f32);
    }

    pub fn stop_selection(&mut self) {
        self.is_selecting = false;
        if let Some(rect) = &self.select_rect_elem {
            let _ = hide_selection_rect(rect);
        }
        self.selection_rect = None;
        self.selection_start = (0.0f32, 0.0f32);
    }

    pub fn with_selecting_start_rect_and_clear_blocks(
        &mut self,
        is_selecting: bool,
        selection_start: Position,
        selection_rect: Option<(f32, f32, f32, f32)>,
    ) {
        self.is_selecting = is_selecting;
        self.selection_rect = selection_rect;
        self.selection_start = selection_start;
        self.selected_blocks.clear();
    }

    pub fn with_selecting_start_and_rect(
        &mut self,
        is_selecting: bool,
        selection_start: Position,
        selection_rect: Option<(f32, f32, f32, f32)>,
    ) {
        self.is_selecting = is_selecting;
        self.selection_rect = selection_rect;
        self.selection_start = selection_start;
    }

    pub(crate) fn with_cleared_blocks(&mut self, block_id: BlockId) {
        let updated_selections: HashSet<BlockId> = self
            .selected_blocks
            .iter()
            .filter(|&&id| id != block_id)
            .map(|&id| if id > block_id { id - 1 } else { id })
            .collect();

        self.selected_blocks = updated_selections;
    }
}

struct ProtectedSource {
    source_index: usize,
    input_ids: Vec<BlockId>,
    target_ids: Vec<BlockId>,
    // The next graph ID after loading this Source; orders targetless Sources without a Target block.
    after_loaded_id: BlockId,
}

type MixerIngress = (Option<BlockId>, std::sync::Arc<str>);

struct LoadedMixer {
    source_index: usize,
    name: String,
    ingress: Vec<MixerIngress>,
}

struct EditorState {
    source_revision: Option<String>,
    // Accepted provider metadata advances with the revision; Mixer membership stays frozen.
    accepted_providers: Option<Vec<ConfigProviderDto>>,
    address_epoch: u64,
    loaded_config: Option<Rc<AppConfigDto>>,
    // Original canvas addresses are session-local; never serialize them as Mixer endpoints.
    loaded_mixers: HashMap<BlockId, LoadedMixer>,
    protected_sources: Vec<ProtectedSource>,
    canvas_offset: Position,
    zoom_factor: f32,
    pinch_distance: Option<f32>,
    pan_start: Position,
    drag: DragState,
    selection: SelectionState,
    next_id: BlockId,
    blocks: Vec<Block>,
    connections: Vec<Connection>,
    block_elements: HashMap<BlockId, HtmlElement>,
    connection_elements: HashMap<(BlockId, BlockId), Element>,
    pending_line: Option<(Position, Position)>,
    pending_line_element: Option<Element>,
    pending_connection: Option<BlockId>,
    is_panning: bool,
}

impl Default for EditorState {
    fn default() -> Self {
        Self {
            source_revision: None,
            accepted_providers: None,
            address_epoch: 0,
            loaded_config: None,
            loaded_mixers: HashMap::new(),
            protected_sources: Vec::new(),
            canvas_offset: (0.0f32, 0.0f32),
            zoom_factor: 1.0,
            pinch_distance: None,
            pan_start: (0.0f32, 0.0f32),
            drag: DragState::default(),
            selection: SelectionState::default(),
            next_id: 1,
            blocks: Vec::<Block>::new(),
            connections: Vec::<Connection>::new(),
            block_elements: HashMap::<BlockId, HtmlElement>::new(),
            connection_elements: HashMap::<(BlockId, BlockId), Element>::new(),
            pending_line: None,
            pending_line_element: None,
            pending_connection: None,
            is_panning: false,
        }
    }
}

impl EditorState {
    pub fn get_block(&self, block_id: BlockId) -> Option<&Block> {
        block_id.checked_sub(1).and_then(|idx| self.blocks.get(idx as usize))
    }

    pub fn get_block_mut(&mut self, block_id: BlockId) -> Option<&mut Block> {
        block_id.checked_sub(1).and_then(|idx| self.blocks.get_mut(idx as usize))
    }

    fn accept_saved_sources(
        &mut self,
        request_revision: Option<&str>,
        revision: Option<String>,
        providers: Option<Vec<ConfigProviderDto>>,
    ) -> bool {
        // A config refresh may have already advanced the mounted graph while the POST was in flight.
        if self.source_revision.as_deref() != request_revision {
            return false;
        }
        self.source_revision = revision;
        self.accepted_providers = providers;
        true
    }

    fn replace_graph(&mut self, mut graph: Self) {
        self.selection.reset_selection();
        graph.selection.select_rect_elem = self.selection.select_rect_elem.take();
        graph.address_epoch = self.address_epoch.wrapping_add(1);
        *self = graph;
    }

    fn form_token(&self, block_id: BlockId) -> BlockFormToken {
        BlockFormToken { block_id, address_epoch: self.address_epoch }
    }

    fn apply_block_form(&mut self, token: BlockFormToken, instance: BlockInstance) -> bool {
        if token.address_epoch != self.address_epoch {
            return false;
        }
        let Some(block) = self.get_block_mut(token.block_id) else { return false };
        block.instance = match instance {
            BlockInstance::Input(input_cfg) => {
                let mut normalized_input = input_cfg.as_ref().clone();
                normalize_input_type_by_url(&mut normalized_input, block.block_type);
                BlockInstance::Input(Rc::new(normalized_input))
            }
            other => other,
        };
        true
    }

    // Canvas IDs are one-based indexes, not persistent block identity.
    fn remove_block(&mut self, id: BlockId) -> bool {
        if self.get_block(id).is_none() {
            return false;
        }
        self.blocks.remove(usize::from(id) - 1);
        self.connections.retain(|connection| connection.from != id && connection.to != id);
        for block in &mut self.blocks[usize::from(id) - 1..] {
            block.id -= 1;
        }

        for conn in &mut self.connections {
            if conn.from > id {
                conn.from -= 1;
            }
            if conn.to > id {
                conn.to -= 1;
            }
        }
        self.next_id -= 1;
        self.address_epoch = self.address_epoch.wrapping_add(1);
        true
    }

    pub fn clear_pending(&mut self) {
        self.pending_connection = None;
        self.pending_line = None;
        self.pending_line_element = None;
    }
}

fn clear_active_interaction(editor_state: &mut EditorState) -> bool {
    let had_active_interaction = editor_state.is_panning
        || editor_state.drag.block_id.is_some()
        || editor_state.selection.is_selecting
        || editor_state.selection.selection_rect.is_some()
        || editor_state.pinch_distance.is_some();
    editor_state.block_elements.clear();
    editor_state.connection_elements.clear();
    if editor_state.drag.block_id.is_some() {
        editor_state.drag.reset_dragging();
    }
    editor_state.selection.stop_selection();
    editor_state.is_panning = false;
    editor_state.pinch_distance = None;
    had_active_interaction
}

fn is_canvas_background(target: Option<&web_sys::Element>, canvas: Option<&web_sys::Element>) -> bool {
    let (Some(target), Some(canvas)) = (target, canvas) else {
        return false;
    };
    target.is_same_node(Some(canvas)) || target.tag_name().eq_ignore_ascii_case("svg")
}

fn start_canvas_pan(editor_state: &mut EditorState, client_x: f32, client_y: f32) {
    editor_state.selection.reset_selection();
    editor_state.is_panning = true;
    editor_state.pan_start = (client_x, client_y);
}

fn pan_canvas(editor_state: &mut EditorState, client_x: f32, client_y: f32) -> MoveBlockParams {
    let (start_x, start_y) = editor_state.pan_start;
    let dx = client_x - start_x;
    let dy = client_y - start_y;
    let (canvas_ox, canvas_oy) = editor_state.canvas_offset;
    editor_state.canvas_offset = (canvas_ox + dx, canvas_oy + dy);
    editor_state.pan_start = (client_x, client_y);

    let initial_positions: Vec<(BlockId, Position)> = editor_state.blocks.iter().map(|b| (b.id, b.position)).collect();

    (0.0, 0.0, (0.0, 0.0), initial_positions)
}

fn start_block_drag(editor_state: &mut EditorState, block_id: BlockId, canvas_pos: (f32, f32), ctrl_key: bool) {
    let Some(block) = editor_state.get_block(block_id).cloned() else {
        return;
    };

    editor_state.selection.group_initial_positions.clear();
    editor_state.drag.dragging_group.clear();

    let (selected_blocks, new_selection) = {
        let is_selected = editor_state.selection.selected_blocks.contains(&block_id);

        if is_selected && ctrl_key {
            editor_state.selection.selected_blocks.remove(&block_id);
            (editor_state.selection.selected_blocks.clone(), None)
        } else if !is_selected {
            (HashSet::from([block_id]), Some(block_id))
        } else {
            (editor_state.selection.selected_blocks.clone(), None)
        }
    };

    let initial_pos: Vec<(BlockId, Position)> =
        selected_blocks.iter().filter_map(|id| editor_state.get_block(*id).map(|b| (*id, b.position))).collect();

    editor_state.drag.dragging_group = selected_blocks;
    editor_state.selection.group_initial_positions = initial_pos;

    editor_state
        .drag
        .with_drag_block_offset(block_id, (canvas_pos.0 - block.position.0, canvas_pos.1 - block.position.1));

    if let Some(block) = new_selection {
        if !ctrl_key {
            editor_state.selection.selected_blocks.clear();
        }
        editor_state.selection.selected_blocks.insert(block);
    }

    editor_state.selection.group_anchor_mouse = canvas_pos;
}

fn compute_drag_move_params(editor_state: &EditorState, canvas_x: f32, canvas_y: f32) -> Option<MoveBlockParams> {
    let block_id = editor_state.drag.block_id?;
    if editor_state.drag.dragging_group.contains(&block_id)
        && !editor_state.selection.group_initial_positions.is_empty()
    {
        Some((
            canvas_x,
            canvas_y,
            editor_state.selection.group_anchor_mouse,
            editor_state.selection.group_initial_positions.clone(),
        ))
    } else {
        editor_state.get_block(block_id).map(|block| {
            (canvas_x, canvas_y, editor_state.selection.group_anchor_mouse, vec![(block_id, block.position)])
        })
    }
}

fn screen_from_world(position: Position, canvas_offset: Position, zoom_factor: f32) -> Position {
    ((position.0 * zoom_factor) + canvas_offset.0, (position.1 * zoom_factor) + canvas_offset.1)
}

fn world_from_screen(position: Position, canvas_offset: Position, zoom_factor: f32) -> Position {
    ((position.0 - canvas_offset.0) / zoom_factor, (position.1 - canvas_offset.1) / zoom_factor)
}

fn clamp_zoom_factor(zoom_factor: f32) -> f32 { zoom_factor.clamp(MIN_ZOOM_FACTOR, MAX_ZOOM_FACTOR) }

fn initial_layout_view_transform() -> (Position, f32) { ((0.0, 0.0), 1.0) }

fn reset_layout_view(editor_state: &mut EditorState) {
    let (offset, zoom) = initial_layout_view_transform();
    editor_state.canvas_offset = offset;
    editor_state.zoom_factor = zoom;
}

fn apply_zoom_at_screen_point(editor_state: &mut EditorState, next_zoom: f32, anchor_screen: Position) -> bool {
    let next_zoom = clamp_zoom_factor(next_zoom);
    if (next_zoom - editor_state.zoom_factor).abs() < f32::EPSILON {
        return false;
    }

    let world_anchor = world_from_screen(anchor_screen, editor_state.canvas_offset, editor_state.zoom_factor);
    editor_state.zoom_factor = next_zoom;
    editor_state.canvas_offset =
        (anchor_screen.0 - (world_anchor.0 * next_zoom), anchor_screen.1 - (world_anchor.1 * next_zoom));
    true
}

/// The instance a new block starts with. A plugin tile's block already names
/// its plugin, so its form opens with the plugin's own fields.
fn create_instance(spec: &BlockSpec) -> BlockInstance {
    match spec.block_type {
        BlockType::InputXtream => BlockInstance::Input(Rc::new(ConfigInputDto::new_with_type(InputType::Xtream))),
        BlockType::InputMediaServer => {
            BlockInstance::Input(Rc::new(ConfigInputDto::new_with_type(InputType::Jellyfin)))
        }
        BlockType::Target | BlockType::TargetMixer => {
            // A Mixer Target is a Target whose `mix` is present, even before it has any channel.
            let dto = ConfigTargetDto {
                mix: (spec.block_type == BlockType::TargetMixer).then(shared::model::MixerTargetDto::default),
                name: String::new(),
                ..ConfigTargetDto::default()
            };
            BlockInstance::Target(Rc::new(dto))
        }
        BlockType::OutputM3u => BlockInstance::Output(Rc::new(TargetOutputDto::M3u(M3uTargetOutputDto::default()))),
        BlockType::OutputXtream => {
            BlockInstance::Output(Rc::new(TargetOutputDto::Xtream(XtreamTargetOutputDto::default())))
        }
        BlockType::OutputHdHomeRun => {
            BlockInstance::Output(Rc::new(TargetOutputDto::HdHomeRun(HdHomeRunTargetOutputDto::default())))
        }
        BlockType::OutputStrm => BlockInstance::Output(Rc::new(TargetOutputDto::Strm(StrmTargetOutputDto::default()))),
        BlockType::OutputPlugin => BlockInstance::Output(Rc::new(TargetOutputDto::Plugin(PluginTargetOutputDto {
            plugin: spec.plugin.clone().unwrap_or_default(),
            ..PluginTargetOutputDto::default()
        }))),
        BlockType::Mixer => BlockInstance::Mixer { draft_id: new_mixer_draft_id() },
    }
}

/// Identity of a Mixer block that has no saved definition yet.
fn new_mixer_draft_id() -> String { format!("mixer:{}", fastrand::u64(..)) }

fn create_block(block_id: BlockId, block_type: BlockType, instance: BlockInstance) -> Block {
    Block { id: block_id, loaded_id: None, block_type, position: (0.0, 0.0), instance }
}

fn create_output_instance(output: &TargetOutputDto) -> (BlockInstance, BlockType) {
    match output {
        TargetOutputDto::Xtream(dto) => {
            (BlockInstance::Output(Rc::new(TargetOutputDto::Xtream(dto.clone()))), BlockType::OutputXtream)
        }
        TargetOutputDto::M3u(dto) => {
            (BlockInstance::Output(Rc::new(TargetOutputDto::M3u(dto.clone()))), BlockType::OutputM3u)
        }
        TargetOutputDto::Strm(dto) => {
            (BlockInstance::Output(Rc::new(TargetOutputDto::Strm(dto.clone()))), BlockType::OutputStrm)
        }
        TargetOutputDto::HdHomeRun(dto) => {
            (BlockInstance::Output(Rc::new(TargetOutputDto::HdHomeRun(dto.clone()))), BlockType::OutputHdHomeRun)
        }
        TargetOutputDto::Plugin(dto) => {
            (BlockInstance::Output(Rc::new(TargetOutputDto::Plugin(dto.clone()))), BlockType::OutputPlugin)
        }
    }
}

fn load_editor_graph(base: Rc<AppConfigDto>) -> EditorState {
    let entries = map_sources_to_playlist_rows(&base.sources);
    let mut current_id = 1;
    let mut gen_blocks = Vec::new();
    let mut gen_connections = Vec::new();
    let mut protected_sources = Vec::new();
    let mut mixer_input_edges = Vec::<(BlockId, shared::model::MixerInputRefDto)>::new();
    let mut added_inputs = HashMap::<String, BlockId>::new();
    // The row projection preserves the base Source and Target order, even for shared inputs.
    for (source_index, (inputs, targets)) in entries.iter().enumerate() {
        let mut input_ids = vec![];
        for input_row in inputs {
            match input_row.as_ref() {
                InputRow::Input(input_config) => {
                    let dedupe_key = input_dedupe_key(input_config);

                    let block_id = if let Some(key) = dedupe_key {
                        if let Some(&existing_id) = added_inputs.get(&key) {
                            existing_id
                        } else {
                            let id = current_id;
                            current_id += 1;
                            added_inputs.insert(key, id);
                            gen_blocks.push(create_block(
                                id,
                                BlockType::from(input_config.input_type),
                                BlockInstance::Input(input_config.clone()),
                            ));
                            id
                        }
                    } else {
                        let id = current_id;
                        current_id += 1;
                        gen_blocks.push(create_block(
                            id,
                            BlockType::from(input_config.input_type),
                            BlockInstance::Input(input_config.clone()),
                        ));
                        id
                    };
                    input_ids.push(block_id);
                }
                InputRow::Alias(_, _) => {}
            }
        }
        let mut target_ids = Vec::with_capacity(targets.len());
        for target_config in targets {
            let target_id = current_id;
            current_id += 1;
            target_ids.push(target_id);
            let target_type = if target_config.mix.is_some() { BlockType::TargetMixer } else { BlockType::Target };
            gen_blocks.push(create_block(target_id, target_type, BlockInstance::Target(target_config.clone())));
            input_ids.iter().for_each(|input_id| {
                gen_connections.push(Connection { from: *input_id, to: target_id });
            });

            for output in &target_config.output {
                let (block_instance, block_type) = create_output_instance(output);
                let output_id = current_id;
                current_id += 1;
                let block = create_block(output_id, block_type, block_instance);
                gen_blocks.push(block);
                gen_connections.push(Connection { from: target_id, to: output_id });
            }
        }
        if !base.sources.sources[source_index].mixers.is_empty() || (targets.is_empty() && !input_ids.is_empty()) {
            protected_sources.push(ProtectedSource {
                source_index,
                input_ids,
                target_ids,
                after_loaded_id: current_id,
            });
        }
    }

    // Allocate Mixer blocks after all publication paths so their presence does not renumber Targets.
    // A Mixer feeds only saved Targets. Output blocks are built from their Target above.
    let mut mixer_target_edges = Vec::<(BlockId, String)>::new();
    let mut mixer_owners = Vec::new();
    for (source_index, source) in base.sources.sources.iter().enumerate() {
        for mixer in &source.mixers {
            let mixer_id = current_id;
            current_id += 1;
            mixer_owners.push((mixer_id, source_index, mixer.name.clone()));
            gen_blocks.push(create_block(
                mixer_id,
                BlockType::Mixer,
                BlockInstance::Mixer {
                    draft_id: format!("{}:{}", base.sources.sources[source_index].source_key, mixer.name),
                },
            ));
            let input_refs = if mixer.has_explicit_input_wiring() {
                mixer.input_refs.clone()
            } else {
                base.sources.sources[source_index]
                    .inputs
                    .iter()
                    .map(|name| shared::model::MixerInputRefDto {
                        source_key: base.sources.sources[source_index].source_key.clone(),
                        input_name: name.clone(),
                    })
                    .collect::<Vec<_>>()
            };
            mixer_input_edges.extend(input_refs.into_iter().map(|input_ref| (mixer_id, input_ref)));
            mixer_target_edges.extend(mixer.targets.iter().cloned().map(|target_name| (mixer_id, target_name)));
        }
    }
    for (mixer_id, target_name) in mixer_target_edges {
        if let Some(target) = gen_blocks
            .iter()
            .find(|block| matches!(&block.instance, BlockInstance::Target(target) if target.name == target_name))
        {
            gen_connections.push(Connection { from: mixer_id, to: target.id });
        }
    }

    // Also include standalone inputs from sources.yml that are currently not wired to any source.
    for input_config in &base.sources.inputs {
        let dedupe_key = input_dedupe_key(input_config);
        if let Some(ref key) = dedupe_key {
            if added_inputs.contains_key(key) {
                continue;
            }
        }

        let block_id = current_id;
        current_id += 1;
        if let Some(key) = dedupe_key {
            added_inputs.insert(key, block_id);
        }
        gen_blocks.push(create_block(
            block_id,
            BlockType::from(input_config.input_type),
            BlockInstance::Input(Rc::new(input_config.clone())),
        ));
    }
    for (mixer_id, input_ref) in mixer_input_edges {
        let input_name = input_ref.input_name;
        // Only the Xtream input tile feeds a Mixer, for saved wires and legacy wiring alike.
        let is_xtream_input =
            base.sources.inputs.iter().any(|input| input.name == input_name && input.input_type.is_xtream());
        let reference_resolves = is_xtream_input
            && base
                .sources
                .sources
                .iter()
                .any(|source| source.source_key == input_ref.source_key && source.inputs.contains(&input_name));
        let input_block = reference_resolves.then(|| {
            let owner_index = base.sources.sources.iter().position(|source| source.source_key == input_ref.source_key)?;
            let source_rows = entries.get(owner_index)?;
            let row_input = source_rows.0.iter().find_map(|row| match row.as_ref() {
                InputRow::Input(input) if input.name == input_name => Some(input),
                _ => None,
            })?;
            gen_blocks.iter().find(|block| {
                matches!(&block.instance, BlockInstance::Input(input) if input.id == row_input.id && input.name == input_name)
            })
        }).flatten();
        if let Some(input_block) = input_block {
            gen_connections.push(Connection { from: input_block.id, to: mixer_id });
        }
    }
    for block in &mut gen_blocks {
        if !block.block_type.is_output() {
            block.loaded_id = Some(block.id);
        }
    }
    let mut state = EditorState {
        accepted_providers: base.sources.provider.clone(),
        loaded_config: Some(base),
        protected_sources,
        blocks: gen_blocks,
        connections: gen_connections,
        next_id: current_id,
        ..EditorState::default()
    };
    state.loaded_mixers = mixer_owners
        .into_iter()
        .map(|(id, source_index, name)| (id, LoadedMixer { source_index, name, ingress: mixer_ingress(&state, id) }))
        .collect();
    state
}

fn mixer_ingress(state: &EditorState, mixer: BlockId) -> Vec<MixerIngress> {
    connected_inputs(state, mixer).map(|(block, input)| (block.loaded_id, input.name.clone())).collect()
}

fn normalize_input_type_by_url(input: &mut ConfigInputDto, block_type: BlockType) {
    let is_batch_url = input.url.trim().starts_with(BATCH_SCHEME_PREFIX) || input.is_inline_batch();
    match block_type {
        BlockType::InputXtream => {
            input.input_type = if is_batch_url { InputType::XtreamBatch } else { InputType::Xtream };
        }
        BlockType::InputMediaServer if !input.input_type.is_media_server() => {
            input.input_type = InputType::Jellyfin;
        }
        _ => {}
    }
}

/// Builds a collision-free `<base>_copy` name (then `_copy_2`, `_copy_3`, ...) for a duplicated block.
/// Returns an empty string for an empty base so unnamed blocks stay unnamed.
fn unique_copy_name(base: &str, existing: &HashSet<String>) -> String {
    let base = base.trim();
    if base.is_empty() {
        return String::new();
    }
    let first = format!("{base}_copy");
    if !existing.contains(&first) {
        return first;
    }
    let mut counter = 2;
    loop {
        let candidate = format!("{base}_copy_{counter}");
        if !existing.contains(&candidate) {
            return candidate;
        }
        counter += 1;
    }
}

fn duplicate_selected_blocks(editor_state: &mut EditorState) -> bool {
    let mut selected: Vec<BlockId> = editor_state.selection.selected_blocks.iter().copied().collect();
    if selected.is_empty() {
        return false;
    }
    // Clone in id order so new ids are allocated deterministically.
    selected.sort_unstable();
    let selected_set: HashSet<BlockId> = selected.iter().copied().collect();

    // Track names per namespace, kept current as clone names are minted.
    let mut input_names: HashSet<String> = editor_state
        .blocks
        .iter()
        .filter_map(|b| match &b.instance {
            BlockInstance::Input(dto) => Some(dto.name.to_string()),
            _ => None,
        })
        .collect();
    let mut target_names: HashSet<String> = editor_state
        .blocks
        .iter()
        .filter_map(|b| match &b.instance {
            BlockInstance::Target(dto) => Some(dto.name.clone()),
            _ => None,
        })
        .collect();

    let mut old_to_new: HashMap<BlockId, BlockId> = HashMap::new();
    let mut new_blocks: Vec<Block> = Vec::with_capacity(selected.len());

    for old_id in &selected {
        let Some(source) = editor_state.blocks.iter().find(|b| b.id == *old_id) else {
            continue;
        };
        // A Mixer saved by the previous format cannot be edited, so a copy could never be confirmed.
        if matches!(source.instance, BlockInstance::Mixer { .. }) {
            continue;
        }
        let block_type = source.block_type;
        let position = (source.position.0 + CLONE_OFFSET, source.position.1 + CLONE_OFFSET);
        let source_instance = source.instance.clone();
        let new_id = editor_state.next_id;
        editor_state.next_id += 1;
        old_to_new.insert(*old_id, new_id);

        let instance = match &source_instance {
            BlockInstance::Input(dto) => {
                let mut cloned = dto.as_ref().clone();
                let old_name = cloned.name.to_string();
                let new_name = unique_copy_name(&old_name, &input_names);
                if !new_name.is_empty() {
                    input_names.insert(new_name.clone());
                    cloned.name = new_name.into();
                }
                BlockInstance::Input(Rc::new(cloned))
            }
            BlockInstance::Target(dto) => {
                let mut cloned = dto.as_ref().clone();
                let new_name = unique_copy_name(&cloned.name, &target_names);
                if !new_name.is_empty() {
                    target_names.insert(new_name.clone());
                    cloned.name = new_name;
                }
                BlockInstance::Target(Rc::new(cloned))
            }
            BlockInstance::Output(dto) => BlockInstance::Output(Rc::new(dto.as_ref().clone())),
            BlockInstance::Mixer { .. } => continue,
        };

        // Clones retain the DTO's fields, but are never members of the original Source.
        new_blocks.push(Block { position, ..create_block(new_id, block_type, instance) });
    }

    if new_blocks.is_empty() {
        return false;
    }

    // Duplicate connections fully contained in the selection.
    let cloned_connections: Vec<Connection> = editor_state
        .connections
        .iter()
        .filter(|c| selected_set.contains(&c.from) && selected_set.contains(&c.to))
        .filter_map(|c| match (old_to_new.get(&c.from), old_to_new.get(&c.to)) {
            (Some(&from), Some(&to)) => Some(Connection { from, to }),
            _ => None,
        })
        .collect();

    let new_ids: HashSet<BlockId> = new_blocks.iter().map(|b| b.id).collect();
    editor_state.blocks.extend(new_blocks);
    editor_state.connections.extend(cloned_connections);
    editor_state.selection.selected_blocks = new_ids;
    editor_state.block_elements.clear();
    editor_state.connection_elements.clear();
    true
}

fn input_dedupe_key(input_config: &ConfigInputDto) -> Option<String> {
    if input_config.id > 0 {
        Some(format!("id:{}", input_config.id))
    } else if !input_config.name.is_empty() {
        Some(format!("name:{}", input_config.name))
    } else {
        None
    }
}

fn output_has_target_curation(state: &EditorState, output_id: BlockId) -> bool {
    state.connections.iter().filter(|connection| connection.to == output_id).any(|connection| {
        state
            .get_block(connection.from)
            .is_some_and(|block| matches!(&block.instance, BlockInstance::Target(target) if target.curation.is_some()))
    })
}

fn connected_inputs(state: &EditorState, target_id: BlockId) -> impl Iterator<Item = (&Block, &ConfigInputDto)> {
    state.connections.iter().filter(move |conn| conn.to == target_id).filter_map(|conn| {
        let block = state.get_block(conn.from)?;
        match &block.instance {
            BlockInstance::Input(input) if block.block_type.is_input() => Some((block, input.as_ref())),
            _ => None,
        }
    })
}

fn rebuild_target(state: &EditorState, target_id: BlockId, dto: &ConfigTargetDto) -> ConfigTargetDto {
    let mut target = dto.clone();
    target.output = state
        .connections
        .iter()
        .filter(|conn| conn.from == target_id)
        .filter_map(|conn| {
            let block = state.get_block(conn.to)?;
            match &block.instance {
                BlockInstance::Output(output) if block.block_type.is_output() => Some(output.as_ref().clone()),
                _ => None,
            }
        })
        .collect();
    target
}

#[derive(Default)]
struct RebuiltProtectedSources {
    by_first_target: HashMap<BlockId, ConfigSourceDto>,
    targetless: Vec<(BlockId, ConfigSourceDto)>,
    mixer_only_targets: HashSet<BlockId>,
}

fn rebuild_protected_sources(
    base: &SourcesConfigDto,
    state: &EditorState,
    inputs: &[ConfigInputDto],
) -> Result<RebuiltProtectedSources, String> {
    let mut protected = RebuiltProtectedSources::default();
    if state.protected_sources.is_empty() {
        return Ok(protected);
    }
    let loaded_blocks: HashMap<_, _> =
        state.blocks.iter().filter_map(|block| block.loaded_id.map(|loaded_id| (loaded_id, block))).collect();
    let mut input_name_counts = HashMap::new();
    for input in inputs {
        *input_name_counts.entry(input.name.trim()).or_insert(0) += 1;
    }
    for group in &state.protected_sources {
        let original = base
            .sources
            .get(group.source_index)
            .ok_or_else(|| "Mixer Source identity changed; reload before saving.".to_owned())?;
        if original.mixers.is_empty() {
            // This Target-less Source only qualifies Input wires. A removed Input need not
            // retain its registry entry; any remaining wires are handled by the save below.
            let names = original
                .inputs
                .iter()
                .filter(|name| inputs.iter().any(|input| input.name == **name))
                .cloned()
                .collect::<Vec<_>>();
            if !names.is_empty() {
                protected
                    .targetless
                    .push((group.after_loaded_id, ConfigSourceDto { inputs: names, ..original.clone() }));
            }
            continue;
        }
        let fail = |reason: &str| format!("Cannot save Source {} with Mixers: {reason}", group.source_index + 1);
        // Saved references use the original names and order. A matching name on a different
        // block is not a substitute for the loaded input, and normalized names cannot shadow it.
        if group.input_ids.len() != original.inputs.len()
            || group.input_ids.iter().zip(&original.inputs).any(|(id, name)| {
                !matches!(loaded_blocks.get(id).map(|block| &block.instance),
                Some(BlockInstance::Input(input)) if input.name == *name)
                    || input_name_counts.get(name.trim()) != Some(&1)
            })
        {
            return Err(fail("restore its original input blocks and names."));
        }
        let surviving_targets = group
            .target_ids
            .iter()
            .zip(&original.targets)
            .filter_map(|(target_id, previous_target)| {
                state
                    .blocks
                    .iter()
                    .find(|block| block.loaded_id == Some(*target_id))
                    .map(|block| (block, previous_target))
            })
            .collect::<Vec<_>>();
        if surviving_targets.is_empty() {
            protected.targetless.push((group.after_loaded_id, original.clone()));
            continue;
        }
        // The graph represents incoming links, not the order in which those links were drawn.
        // Compare the original membership (including multiplicity), then retain the YAML order.
        let mut expected_inputs = group.input_ids.iter().copied().map(Some).collect::<Vec<_>>();
        expected_inputs.sort_unstable();
        let mut rebuilt = ConfigSourceDto { targets: Vec::new(), ..original.clone() };
        let mut first_target_id = None;
        for (block, previous_target) in surviving_targets {
            if block.loaded_id.is_none() {
                return Err(fail("a new Target cannot be rebound to the Mixer Source."));
            }
            let BlockInstance::Target(target) = &block.instance else {
                return Err(fail("restore its original Target blocks."));
            };
            let mut incoming = connected_inputs(state, block.id).map(|(input, _)| input.loaded_id).collect::<Vec<_>>();
            incoming.sort_unstable();
            if incoming != expected_inputs {
                // Keep legacy Mixer bindings local, but an ordinary Target may move out of the
                // storage Source when it replaces all direct Inputs with a real Mixer wire.
                if target.mixer.is_none()
                    && previous_target.mixer.is_none()
                    && incoming.is_empty()
                    && state.connections.iter().any(|edge| {
                        edge.to == block.id
                            && state.get_block(edge.from).is_some_and(|provider| provider.block_type.is_mixer())
                    })
                {
                    protected.mixer_only_targets.insert(block.id);
                    continue;
                }
                return Err(fail(&format!("restore the original input connections for Target '{}'.", target.name)));
            }
            if target.mixer != previous_target.mixer
                || target.mixer.as_ref().is_some_and(|name| !original.mixers.iter().any(|mixer| mixer.name == *name))
            {
                return Err(fail(&format!(
                    "Target '{}' must keep its original source-local Mixer binding.",
                    target.name
                )));
            }
            first_target_id.get_or_insert(block.id);
            rebuilt.targets.push(rebuild_target(state, block.id, target));
        }
        if let Some(id) = first_target_id {
            protected.by_first_target.insert(id, rebuilt);
        } else {
            protected.targetless.push((group.after_loaded_id, rebuilt));
        }
    }
    Ok(protected)
}

#[cfg(test)]
fn mixer_owner_and_name<'a>(sources: &'a SourcesConfigDto, draft_id: &str) -> Option<(usize, &'a MixerDto)> {
    sources.sources.iter().enumerate().find_map(|(index, source)| {
        source
            .mixers
            .iter()
            .find(|mixer| format!("{}:{}", source.source_key, mixer.name) == draft_id)
            .map(|mixer| (index, mixer))
    })
}

/// Offer connected Xtream tiles, including unsaved Inputs with no catalog yet. Only an
/// untouched legacy Mixer without explicit wires can also show Inputs of saved candidates.
fn mixer_checkout_inputs(
    editor_state: &EditorState,
    mixer: BlockId,
    saved_mixer: Option<&shared::model::MixerDto>,
) -> Vec<std::sync::Arc<str>> {
    let Some(config) = &editor_state.loaded_config else { return Vec::new() };
    let source_inputs: HashSet<&str> =
        config.sources.sources.iter().flat_map(|source| &source.inputs).map(AsRef::as_ref).collect();
    let eligible: HashSet<&str> = config
        .sources
        .inputs
        .iter()
        .filter(|input| input.input_type.is_xtream() && source_inputs.contains(input.name.as_ref()))
        .map(|input| input.name.as_ref())
        .collect();
    let mut seen = HashSet::new();
    let mut inputs: Vec<_> = connected_inputs(editor_state, mixer)
        .filter(|(block, _)| block.block_type == BlockType::InputXtream)
        .map(|(_, input)| input.name.clone())
        .filter(|name| seen.insert(name.clone()))
        .collect();
    let Some(saved) = saved_mixer.filter(|saved| !saved.has_explicit_input_wiring()) else { return inputs };
    for candidate in saved.live.iter().flat_map(|channel| &channel.candidates) {
        let name = &candidate.input;
        if eligible.contains(name.as_ref()) && seen.insert(name.clone()) {
            inputs.push(name.clone());
        }
    }
    inputs
}

/// Checkout for a Mixer Target. Its Inputs are the canvas wires; the saved Source of the Target
/// scopes the probe, and an unsaved Target is identified by the unique Source of each Input.
fn mixer_target_selection(state: &EditorState, block_id: BlockId) -> Result<MixerCheckoutSelection, String> {
    let block = state.get_block(block_id).ok_or("The Mixer Target is no longer on the canvas.")?;
    let BlockInstance::Target(target) = &block.instance else { return Err("Not a Mixer Target.".into()) };
    let mix = target.mix.as_ref().ok_or("Not a Mixer Target.")?;
    let sources = &state.loaded_config.as_ref().ok_or("Load Sources before opening Mixer checkout.")?.sources;
    let connected_inputs = mixer_checkout_inputs(state, block_id, None);
    let source_index = block.loaded_id.and_then(|_| {
        sources
            .sources
            .iter()
            .position(|source| source.targets.iter().any(|saved| saved.mix.is_some() && saved.name == target.name))
    });
    let input_refs = connected_inputs
        .iter()
        .filter_map(|name| {
            let mut owners = sources.sources.iter().filter(|source| source.inputs.contains(name));
            let owner = owners.next()?;
            owners
                .next()
                .is_none()
                .then(|| MixerInputRefDto { source_key: owner.source_key.clone(), input_name: name.clone() })
        })
        .collect();
    Ok(MixerCheckoutSelection {
        target_block: Some(state.form_token(block_id)),
        draft_id: format!("mixer-target:{block_id}:{}", state.address_epoch),
        source_index,
        connected_inputs,
        is_existing: block.loaded_id.is_some(),
        initial_mixer: MixerDto {
            name: target.name.clone(),
            enabled: target.enabled,
            live: mix.live.clone(),
            categories: mix.categories.clone(),
            input_refs,
            explicit_input_wiring: true,
            ..Default::default()
        },
        source_revision: state.source_revision.clone(),
    })
}

/// The block a reviewed mix produces for its Mixer Target. The canvas is not changed here. The Target keeps
/// its enabled flag, Inputs and Outputs; only a Target that was never saved takes its name from the checkout.
fn reviewed_mixer_target(
    editor: &EditorState,
    selection: &MixerCheckoutSelection,
    definition: &MixerDto,
) -> Result<(BlockFormToken, BlockInstance), String> {
    let token = selection.target_block.ok_or("This Mixer was saved by the previous format.")?;
    if token.address_epoch != editor.address_epoch {
        return Err("The canvas changed since checkout opened. Reopen the Mixer before saving.".into());
    }
    let mut next = match editor.get_block(token.block_id).map(|block| &block.instance) {
        Some(BlockInstance::Target(target)) if target.mix.is_some() => target.as_ref().clone(),
        _ => return Err("The block is no longer a Mixer Target on the canvas.".into()),
    };
    if !selection.is_existing {
        next.name = definition.name.clone();
    }
    next.mix = Some(shared::model::MixerTargetDto {
        live: definition.live.clone(),
        categories: definition.categories.clone(),
    });
    Ok((token, BlockInstance::Target(Rc::new(next))))
}

/// The Sources payload of a reviewed Mixer Target, with the block to write once Sources accepts it.
/// The reviewed block stands in only while the payload is built and is put back before returning, so a
/// rejected save leaves no edit on the canvas and Cancel still discards the checkout.
fn mixer_target_save(
    editor: &mut EditorState,
    selection: &MixerCheckoutSelection,
    definition: &MixerDto,
) -> Result<(SourcesConfigDto, (BlockFormToken, BlockInstance)), String> {
    let (token, reviewed) = reviewed_mixer_target(editor, selection, definition)?;
    let previous =
        editor.get_block_mut(token.block_id).map(|block| std::mem::replace(&mut block.instance, reviewed.clone()));
    let sources = editor_state_to_sources_config(editor);
    if let (Some(block), Some(previous)) = (editor.get_block_mut(token.block_id), previous) {
        block.instance = previous;
    }
    Ok((sources?, (token, reviewed)))
}

/// Only loaded graph identities refer to saved definitions. A new block's ID is
/// opaque and is never used as a Source key or as the Mixer's name.
fn mixer_checkout_selection(state: &EditorState, block_id: BlockId) -> Result<MixerCheckoutSelection, String> {
    let Some(block) = state.get_block(block_id) else { return Err("Mixer block is no longer on the canvas.".into()) };
    let BlockInstance::Mixer { draft_id } = &block.instance else { return Err("Not a Mixer block.".into()) };
    let sources = &state.loaded_config.as_ref().ok_or("Load Sources before opening Mixer checkout.")?.sources;
    let loaded = block.loaded_id.and_then(|id| state.loaded_mixers.get(&id));
    let saved = loaded.and_then(|mixer| {
        sources.sources.get(mixer.source_index)?.mixers.iter().find(|entry| entry.name == mixer.name)
    });
    if loaded.is_some() && saved.is_none() {
        return Err("The saved Mixer changed; reload Sources before opening checkout.".into());
    }
    let ingress_changed = loaded.is_none_or(|mixer| mixer.ingress != mixer_ingress(state, block_id));
    let connected_inputs = mixer_checkout_inputs(state, block_id, saved.filter(|_| !ingress_changed));
    let source_index = loaded.map(|mixer| mixer.source_index);
    let mut initial_mixer = saved.cloned().unwrap_or_default();
    if ingress_changed {
        let previous_refs = saved.map_or(&[][..], |mixer| mixer.input_refs.as_slice());
        let previous_ingress = loaded.map_or(&[][..], |mixer| mixer.ingress.as_slice());
        initial_mixer.input_refs =
            mixer_input_refs_for_save(sources, state, block_id, previous_refs, previous_ingress)?;
        initial_mixer.explicit_input_wiring = true;
    }
    Ok(MixerCheckoutSelection {
        target_block: None,
        draft_id: draft_id.clone(),
        source_index,
        connected_inputs,
        is_existing: saved.is_some(),
        initial_mixer,
        source_revision: state.source_revision.clone(),
    })
}

/// Resolve a Mixer's Input wires in connection order. An Input name shared by
/// several Sources is ambiguous and fails the save instead of guessing.
fn mixer_input_refs_for_save(
    sources_config: &SourcesConfigDto,
    editor_state: &EditorState,
    mixer: BlockId,
    previous_refs: &[MixerInputRefDto],
    previous_ingress: &[MixerIngress],
) -> Result<Vec<MixerInputRefDto>, String> {
    let mut input_refs = Vec::new();
    for connection in editor_state.connections.iter().filter(|connection| connection.to == mixer) {
        let input_block = editor_state
            .get_block(connection.from)
            .ok_or_else(|| "Mixer wire has a missing Input block.".to_owned())?;
        let BlockInstance::Input(input) = &input_block.instance else {
            return Err("Mixer wires can only reference Input blocks.".to_owned());
        };
        if input_block.block_type != BlockType::InputXtream {
            return Err("A Mixer accepts only Xtream Inputs.".to_owned());
        }
        let retained_block = input_block.loaded_id.is_some()
            && previous_ingress.iter().any(|(id, name)| *id == input_block.loaded_id && *name == input.name);
        let source_key = if let Some(reference) = previous_refs.iter().find(|reference| {
            retained_block
                && reference.input_name == input.name
                && sources_config
                    .sources
                    .iter()
                    .any(|source| source.source_key == reference.source_key && source.inputs.contains(&input.name))
        }) {
            reference.source_key.clone()
        } else {
            let mut owners = sources_config.sources.iter().filter(|source| source.inputs.contains(&input.name));
            let owner = owners.next();
            if owners.next().is_some() {
                return Err(format!(
                    "Cannot save Mixer wire for Input '{}': its Source ownership is ambiguous.",
                    input.name
                ));
            }
            // A new or standalone Input is qualified when the save creates its Source.
            owner.map_or_else(String::new, |source| source.source_key.clone())
        };
        let reference = MixerInputRefDto { source_key, input_name: input.name.clone() };
        if !input_refs.contains(&reference) {
            input_refs.push(reference);
        }
    }
    Ok(input_refs)
}

/// Save the canvas wires of every Mixer into its definition. Egress is always written;
/// an ingress the user did not edit keeps the references exactly as they were loaded.
fn persist_mixer_wires(
    sources_config: &mut SourcesConfigDto,
    editor_state: &EditorState,
    reviewed: Option<(&MixerCheckoutSelection, &MixerDto)>,
) -> Result<(), String> {
    for mixer_block in editor_state.blocks.iter().filter(|block| block.block_type.is_mixer()) {
        let BlockInstance::Mixer { draft_id } = &mixer_block.instance else { continue };
        let loaded = mixer_block.loaded_id.and_then(|id| editor_state.loaded_mixers.get(&id));
        let ingress_unchanged =
            loaded.is_some_and(|mixer| mixer.ingress == mixer_ingress(editor_state, mixer_block.id));
        let draft = reviewed.filter(|(selection, _)| selection.draft_id == *draft_id);
        let previous = if let Some(saved) = loaded {
            let definition = sources_config
                .sources
                .get(saved.source_index)
                .and_then(|source| source.mixers.iter().find(|mixer| mixer.name == saved.name))
                .ok_or("The saved Mixer changed; reload Sources before saving.")?;
            Some(definition)
        } else {
            if draft.is_none() {
                return Err("Open checkout for the new Mixer and confirm it before saving Sources.".into());
            }
            None
        };
        let mut targets = Vec::new();
        for connection in editor_state.connections.iter().filter(|connection| connection.from == mixer_block.id) {
            match editor_state.get_block(connection.to).map(|block| &block.instance) {
                Some(BlockInstance::Target(target)) => targets.push(target.name.clone()),
                _ => return Err("A Mixer may only feed Target blocks.".to_owned()),
            }
        }
        targets.sort();
        targets.dedup();
        let mut mixer = draft.map(|(_, definition)| definition).or(previous).cloned().ok_or("Missing Mixer")?;
        if ingress_unchanged {
            if let Some(previous) = previous {
                mixer.input_refs.clone_from(&previous.input_refs);
                mixer.explicit_input_wiring = previous.explicit_input_wiring;
            }
        } else {
            let previous_refs = previous.map_or(&[][..], |mixer| mixer.input_refs.as_slice());
            let previous_ingress = loaded.map_or(&[][..], |mixer| mixer.ingress.as_slice());
            mixer.input_refs = mixer_input_refs_for_save(
                sources_config,
                editor_state,
                mixer_block.id,
                previous_refs,
                previous_ingress,
            )?;
            mixer.explicit_input_wiring = true;
        }
        mixer.targets = targets;
        if let Some(saved) = loaded {
            let definition = sources_config.sources[saved.source_index]
                .mixers
                .iter_mut()
                .find(|definition| definition.name == saved.name)
                .ok_or("The saved Mixer changed; reload Sources before saving.")?;
            *definition = mixer;
        } else {
            let source_key =
                unique_canvas_source_key(sources_config.sources.iter().map(|source| source.source_key.as_str()));
            sources_config.sources.push(ConfigSourceDto { source_key, mixers: vec![mixer], ..Default::default() });
        }
    }
    Ok(())
}

fn canvas_save_with_mixer(
    state: &EditorState,
    draft_id: &str,
    definition: &MixerDto,
) -> Result<SourcesConfigDto, String> {
    let block = state
        .blocks
        .iter()
        .find(|block| matches!(&block.instance, BlockInstance::Mixer { draft_id: id } if id == draft_id))
        .ok_or("The Mixer block is no longer on the canvas.")?;
    let selection = mixer_checkout_selection(state, block.id)?;
    if definition.name.trim().is_empty()
        || (selection.is_existing && definition.name != selection.initial_mixer.name)
        || definition
            .live
            .iter()
            .flat_map(|channel| &channel.candidates)
            .any(|candidate| !selection.connected_inputs.contains(&candidate.input))
    {
        return Err("Review the Mixer name and candidates for the current canvas wires before saving.".into());
    }
    assemble_canvas_sources(state, Some((&selection, definition)))
}

fn unique_canvas_source_key<'a>(existing: impl Iterator<Item = &'a str> + Clone) -> String {
    loop {
        let key = generate_random_string(32);
        if !existing.clone().any(|existing| existing == key) {
            return key;
        }
    }
}

/// Preserve qualified connections across Target regrouping. An Input whose old Source no
/// longer lists it uses a Target-less registry entry; it never becomes a direct Target wire.
fn finish_mixer_input_refs(base: &SourcesConfigDto, sources: &mut Vec<ConfigSourceDto>, inputs: &[ConfigInputDto]) {
    let references: Vec<_> = sources
        .iter()
        .flat_map(|source| &source.mixers)
        .flat_map(|mixer| {
            mixer
                .input_refs
                .iter()
                .filter(|reference| {
                    mixer.explicit_input_wiring
                        || base.sources.iter().any(|source| {
                            source.source_key == reference.source_key && source.inputs.contains(&reference.input_name)
                        })
                })
                .cloned()
        })
        .collect();
    let mut remapped = HashMap::new();
    for reference in references {
        if remapped.contains_key(&reference)
            || !inputs.iter().any(|input| input.name == reference.input_name)
            || (!reference.source_key.is_empty()
                && sources.iter().any(|source| {
                    source.source_key == reference.source_key && source.inputs.contains(&reference.input_name)
                }))
        {
            continue;
        }
        let mut owners = sources.iter().enumerate().filter(|(_, source)| source.inputs.contains(&reference.input_name));
        let owner = owners.next().map(|(index, _)| index).filter(|_| owners.next().is_none());
        let free_previous_key =
            !reference.source_key.is_empty() && !sources.iter().any(|source| source.source_key == reference.source_key);
        let source_key = if let Some(index) = owner.filter(|_| !free_previous_key) {
            if sources[index].source_key.is_empty() {
                sources[index].source_key =
                    unique_canvas_source_key(sources.iter().map(|source| source.source_key.as_str()));
            }
            sources[index].source_key.clone()
        } else {
            let source_key = if free_previous_key {
                reference.source_key.clone()
            } else {
                unique_canvas_source_key(sources.iter().map(|source| source.source_key.as_str()))
            };
            sources.push(ConfigSourceDto {
                source_key: source_key.clone(),
                inputs: vec![reference.input_name.clone()],
                ..Default::default()
            });
            source_key
        };
        remapped.insert(reference, source_key);
    }
    for reference in sources.iter_mut().flat_map(|source| &mut source.mixers).flat_map(|mixer| &mut mixer.input_refs) {
        if let Some(key) = remapped.get(reference) {
            reference.source_key.clone_from(key);
        }
    }
}

fn editor_state_to_sources_config(editor_state: &EditorState) -> Result<SourcesConfigDto, String> {
    assemble_canvas_sources(editor_state, None)
}

fn assemble_canvas_sources(
    editor_state: &EditorState,
    reviewed: Option<(&MixerCheckoutSelection, &MixerDto)>,
) -> Result<SourcesConfigDto, String> {
    let present_mixers: HashSet<_> = editor_state
        .blocks
        .iter()
        .filter(|block| block.block_type.is_mixer())
        .filter_map(|block| block.loaded_id)
        .collect();
    if let Some((_, missing)) =
        editor_state.loaded_mixers.iter().filter(|(id, _)| !present_mixers.contains(*id)).min_by_key(|(id, _)| **id)
    {
        return Err(format!(
            "Cannot save after deleting Mixer '{}': reload Sources to restore the block. To remove the Mixer, edit source.yml.",
            missing.name
        ));
    }
    let mut sources_config = editor_state.loaded_config.as_ref().map(|cfg| cfg.sources.clone()).unwrap_or_default();
    persist_mixer_wires(&mut sources_config, editor_state, reviewed)?;
    let mut gen_sources = Vec::new();
    let mut gen_inputs = Vec::new();

    for block in editor_state.blocks.iter().filter(|block| block.block_type.is_input()) {
        if let BlockInstance::Input(input) = &block.instance {
            let mut normalized_input = input.as_ref().clone();
            normalize_input_type_by_url(&mut normalized_input, block.block_type);
            gen_inputs.push(normalized_input);
        }
    }

    let RebuiltProtectedSources { mut by_first_target, targetless, mixer_only_targets } =
        rebuild_protected_sources(&sources_config, editor_state, &gen_inputs)?;
    let mut targetless = targetless.into_iter().peekable();
    let protected_targets: HashSet<_> =
        editor_state.protected_sources.iter().flat_map(|group| group.target_ids.iter().copied()).collect();
    let protected_first_targets: HashSet<_> = by_first_target.keys().copied().collect();
    let mut emitted_source_keys = HashSet::new();
    for block in editor_state.blocks.iter().filter(|block| block.block_type.is_target()) {
        // Loaded Targets retain their relative order even when deleted/reindexed. New Targets
        // are appended to the canvas, after every original (including targetless) Source.
        while targetless.peek().is_some_and(|(boundary, _)| block.loaded_id.is_none_or(|id| id >= *boundary)) {
            gen_sources.extend(targetless.next().map(|(_, source)| source));
        }
        if let Some(source) = by_first_target.remove(&block.id) {
            emitted_source_keys.insert(source.source_key.clone());
            gen_sources.push(source);
            continue;
        }
        if mixer_only_targets.contains(&block.id) {
            if let BlockInstance::Target(target) = &block.instance {
                gen_sources.push(ConfigSourceDto {
                    targets: vec![rebuild_target(editor_state, block.id, target)],
                    ..Default::default()
                });
            }
            continue;
        }
        if block.loaded_id.is_some_and(|id| protected_targets.contains(&id)) {
            if protected_first_targets.contains(&block.id) {
                continue;
            }
            continue; // A sibling Target was already rebuilt as part of its original Source.
        }
        if let BlockInstance::Target(target) = &block.instance {
            if target.mixer.is_some() {
                return Err(format!("Cannot save Target '{}': a Mixer-bound Target must remain in its original Source. Remove the duplicate or restore the original graph.", target.name));
            }
            let rebuilt_target = rebuild_target(editor_state, block.id, target);
            if let Some(original) = sources_config.sources.iter().find(|original| {
                original.targets.iter().any(|saved| {
                    saved.id == target.id && (saved.name == target.name || (saved.id != 0 && block.loaded_id.is_some()))
                })
            }) {
                if !original.mixers.is_empty() {
                    let mut incoming: Vec<&str> =
                        connected_inputs(editor_state, block.id).map(|(_, input)| input.name.as_ref()).collect();
                    let mut existing: Vec<&str> = original.inputs.iter().map(AsRef::as_ref).collect();
                    incoming.sort_unstable();
                    existing.sort_unstable();
                    if incoming != existing {
                        return Err(format!(
                            "Cannot save Mixer with a changed direct Input connection for Target '{}'.",
                            target.name
                        ));
                    }
                    if emitted_source_keys.insert(original.source_key.clone()) {
                        let mut source = original.clone();
                        source.targets.clear();
                        source.targets.push(rebuilt_target);
                        gen_sources.push(source);
                    } else if let Some(source) =
                        gen_sources.iter_mut().find(|source| source.source_key == original.source_key)
                    {
                        source.targets.push(rebuilt_target);
                    }
                    continue;
                }
                let inputs: Vec<_> =
                    connected_inputs(editor_state, block.id).map(|(_, input)| input.name.clone()).collect();
                // Leave the original key available for Mixer references if this Target loses all direct Inputs.
                let keeps_input_identity = !inputs.is_empty()
                    || original.inputs.is_empty()
                    || !sources_config.sources.iter().flat_map(|source| &source.mixers).any(|mixer| {
                        mixer.input_refs.iter().any(|reference| reference.source_key == original.source_key)
                    });
                let source_key = if keeps_input_identity && emitted_source_keys.insert(original.source_key.clone()) {
                    original.source_key.clone()
                } else {
                    String::new()
                };
                gen_sources.push(ConfigSourceDto {
                    source_key,
                    inputs,
                    mixers: Vec::new(),
                    targets: vec![rebuilt_target],
                });
            } else {
                gen_sources.push(ConfigSourceDto {
                    inputs: connected_inputs(editor_state, block.id).map(|(_, input)| input.name.clone()).collect(),
                    mixers: Vec::new(),
                    targets: vec![rebuilt_target],
                    ..Default::default()
                });
            }
        }
    }
    gen_sources.extend(targetless.map(|(_, source)| source));

    // Only a new Mixer has no loaded block anchoring its storage Source.
    let loaded_sources = editor_state.loaded_config.as_ref().map_or(0, |config| config.sources.sources.len());
    gen_sources.extend(sources_config.sources.iter().skip(loaded_sources).cloned());
    finish_mixer_input_refs(&sources_config, &mut gen_sources, &gen_inputs);

    // Keep existing Inputs in their loaded order. Moving a Target must not change Input IDs
    // when the loader assigns them again, even if the canvas now draws that Input elsewhere.
    if let Some(config) = &editor_state.loaded_config {
        let previous: HashMap<_, _> = config
            .sources
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, input)| input.id != 0)
            .map(|(index, input)| (input.id, index))
            .collect();
        gen_inputs.sort_by_key(|input| previous.get(&input.id).copied().unwrap_or(usize::MAX));
    }

    // Aggregate per-input providers into the source-level provider list.
    // If any input has provider overrides, build from input-level providers only.
    // Otherwise keep existing source-level providers untouched.
    let has_input_provider_overrides = gen_inputs.iter().any(|input| input.provider.is_some());
    let mut all_providers = if has_input_provider_overrides {
        Vec::new()
    } else {
        editor_state.accepted_providers.clone().unwrap_or_default()
    };
    let mut provider_index_by_name: HashMap<String, usize> =
        all_providers.iter().enumerate().map(|(idx, provider)| (provider.name.to_string(), idx)).collect();
    for input in &gen_inputs {
        if let Some(input_providers) = &input.provider {
            for provider in input_providers {
                let provider_name = provider.name.to_string();
                if let Some(existing_idx) = provider_index_by_name.get(&provider_name).copied() {
                    all_providers[existing_idx] = provider.clone();
                } else {
                    provider_index_by_name.insert(provider_name, all_providers.len());
                    all_providers.push(provider.clone());
                }
            }
        }
    }
    // Keep providers only at source-level to avoid duplicating provider definitions under each input.
    for input in &mut gen_inputs {
        input.provider = None;
    }
    sources_config.provider = if all_providers.is_empty() { None } else { Some(all_providers) };

    sources_config.inputs = gen_inputs;
    sources_config.sources = gen_sources;
    Ok(sources_config)
}

fn validate_canvas_sources(sources: &SourcesConfigDto, config: Option<&AppConfigDto>) -> Result<(), String> {
    let hdhr_overview = config.and_then(|cfg| cfg.config.get_hdhr_device_overview());
    let templates = config.and_then(|cfg| cfg.templates.as_ref().map(|defs| defs.templates.as_slice()));
    sources.clone().prepare(false, hdhr_overview.as_ref(), templates).map_err(|err| err.to_string())
}

// ----------------- Component -----------------
#[component]
pub fn SourceEditor(props: &SourceEditorProps) -> Html {
    let canvas_ref = use_node_ref();
    let config_ctx = use_context::<ConfigContext>().expect("ConfigContext not found");
    let dialog = use_context::<DialogService>().expect("Dialog service not found");
    let services = use_service_context();
    let can_write_sources = services.auth.has_permission(Permission::SourceWrite);
    let translate = use_translation();
    let plugin_ui = use_plugin_ui();

    let force_update = use_state(|| 0);
    // ----------------- virtual canvas offset -----------------
    let editor_state_ref = use_mut_ref(EditorState::default);
    let edit_mode = use_state(|| EditMode::Inactive);
    let selected_source_mixer = use_state(|| None::<MixerCheckoutSelection>);
    let initialized_graph = use_state(|| false);
    let is_local_mode = props.on_sources_change.is_some();
    // Tracks unsaved editor changes for the beforeunload guard
    let is_dirty = use_state(|| false);
    // Monotonic edit revision; a save only clears is_dirty when no edit happened while it was in flight
    let edit_revision = use_mut_ref(|| 0u64);
    let saved_edit_revision = use_mut_ref(|| 0u64);
    let save_in_flight = use_mut_ref(|| false);
    let save_progress = use_force_update();
    // Delete mode toggle
    let delete_mode = use_state(|| false);
    let cursor_grabbing = use_state(|| false);
    let is_mobile = use_state(|| false);
    let sidebar_collapsed = use_state(|| false);
    let zoom_indicator_visible = use_state(|| false);
    let zoom_indicator_timeout = use_mut_ref(|| None::<Timeout>);

    let check_mobile_state = {
        let is_mobile = is_mobile.clone();
        let sidebar_collapsed = sidebar_collapsed.clone();
        Callback::from(move |()| {
            let Some(browser_window) = window() else {
                return;
            };
            if let Ok(inner_width) = browser_window.inner_width() {
                let mobile_view = inner_width.as_f64().unwrap_or(0.0) < 780.0;
                if mobile_view != *is_mobile {
                    is_mobile.set(mobile_view);
                    sidebar_collapsed.set(mobile_view);
                }
            }
        })
    };

    {
        let check_mobile_state = check_mobile_state.clone();
        use_effect_with((), move |()| {
            check_mobile_state.emit(());
            || {}
        });
    }

    let resize_callback_handle = use_mut_ref(|| None::<Closure<dyn FnMut(Event)>>);

    {
        let resize_callback_handle = resize_callback_handle.clone();
        let check_mobile_state = check_mobile_state.clone();
        use_effect_with(check_mobile_state, move |check_mobile_state| {
            let check_mobile_state = check_mobile_state.clone();
            let closure = Closure::<dyn FnMut(Event)>::wrap(Box::new(move |_event: Event| check_mobile_state.emit(())));

            let browser_window = window();
            if let Some(browser_window) = browser_window.as_ref() {
                let _ = browser_window.add_event_listener_with_callback("resize", closure.as_ref().unchecked_ref());
            }
            *resize_callback_handle.borrow_mut() = Some(closure);

            move || {
                if let Some(closure) = resize_callback_handle.borrow_mut().take() {
                    if let Some(browser_window) = browser_window.as_ref() {
                        let _ = browser_window
                            .remove_event_listener_with_callback("resize", closure.as_ref().unchecked_ref());
                    }
                }
            }
        });
    }

    let emit_sources_change = {
        let on_sources_change = props.on_sources_change.clone();
        let editor_state_ref = editor_state_ref.clone();
        let is_dirty = is_dirty.clone();
        let edit_revision = edit_revision.clone();
        Callback::from(move |()| {
            *edit_revision.borrow_mut() += 1;
            is_dirty.set(true);
            if let Some(on_sources_change) = on_sources_change.as_ref() {
                let result = editor_state_to_sources_config(&editor_state_ref.borrow());
                on_sources_change.emit(result);
            }
        })
    };

    // Warn before the browser unloads while the editor holds unsaved changes.
    use_unsaved_changes_guard(*is_dirty && !is_local_mode);

    {
        let config_ctx = config_ctx.clone();
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        let initialized_graph = initialized_graph.clone();
        let edit_mode = edit_mode.clone();
        let services = services.clone();
        let edit_revision = edit_revision.clone();
        let saved_edit_revision = saved_edit_revision.clone();
        let snapshot = config_ctx.config.clone();
        let snapshot_identity = snapshot.as_ref().map(Rc::as_ptr);
        use_effect_with((snapshot_identity, is_local_mode, *initialized_graph), move |(_, local_mode, initialized)| {
            if !(*local_mode && *initialized) && *edit_revision.borrow() == *saved_edit_revision.borrow() {
                if let Some(app_config) = snapshot.as_ref() {
                    let mut graph = load_editor_graph(app_config.clone());
                    if !graph.blocks.is_empty() {
                        layout(&mut graph.blocks, &graph.connections);
                    }
                    graph.source_revision = services.config.sources_revision_for(app_config);
                    editor_state_ref.borrow_mut().replace_graph(graph);
                    edit_mode.set(EditMode::Inactive);
                    force_update.set(*force_update + 1);
                    initialized_graph.set(true);
                }
            }

            || {}
        });
    }

    {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        let emit_sources_change = emit_sources_change.clone();
        let edit_mode = edit_mode.clone();
        let mixer_open = selected_source_mixer.is_some();
        use_key_down((can_write_sources, *force_update, mixer_open), move |event: &KeyboardEvent| {
            if !can_write_sources || mixer_open || event.key() != "Delete" {
                return;
            }
            // Ignore the key while the user is typing in a form field.
            if is_text_input_focused(event) {
                return;
            }

            let mut editor_state = editor_state_ref.borrow_mut();
            let mut ids: Vec<BlockId> = editor_state.selection.selected_blocks.iter().copied().collect();
            if ids.is_empty() {
                return;
            }
            // Delete highest ids first so re-indexing never invalidates a pending id.
            ids.sort_unstable_by(|a, b| b.cmp(a));

            let mut changed = false;
            for id in ids {
                changed |= editor_state.remove_block(id);
            }
            editor_state.selection.reset_selection();
            editor_state.block_elements.clear();
            editor_state.connection_elements.clear();
            drop(editor_state);

            if changed {
                edit_mode.set(EditMode::Inactive);
                event.prevent_default();
                force_update.set(*force_update + 1);
                emit_sources_change.emit(());
            }
        });
    }

    // Duplicate selected blocks (Ctrl/Cmd+D)
    {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        let emit_sources_change = emit_sources_change.clone();
        let mixer_open = selected_source_mixer.is_some();
        use_key_down((can_write_sources, *force_update, mixer_open), move |event: &KeyboardEvent| {
            if !can_write_sources
                || mixer_open
                || !event.key().eq_ignore_ascii_case("d")
                || !(event.ctrl_key() || event.meta_key())
            {
                return;
            }
            // Ignore the key while the user is typing in a form field.
            if is_text_input_focused(event) {
                return;
            }

            let mut editor_state = editor_state_ref.borrow_mut();
            if !duplicate_selected_blocks(&mut editor_state) {
                return;
            }
            drop(editor_state);

            event.prevent_default();
            force_update.set(*force_update + 1);
            emit_sources_change.emit(());
        });
    }

    let collect_block_elements = {
        let editor_state_ref = editor_state_ref.clone();

        Callback::from(move |block_ids: HashSet<BlockId>| {
            let mut editor_state = editor_state_ref.borrow_mut();
            if !editor_state.block_elements.is_empty() {
                return;
            }
            let Some(window) = web_sys::window() else {
                return;
            };
            let Some(document) = window.document() else {
                return;
            };

            for block_id in &block_ids {
                if let Some(el) = document.get_element_by_id(&format!("block-{block_id}")) {
                    if let Ok(div) = el.dyn_into::<HtmlElement>() {
                        editor_state.block_elements.insert(*block_id, div);
                    }
                }

                let mut connections = HashMap::new();
                for conn in &editor_state.connections {
                    if *block_id == conn.from
                        || *block_id == conn.to
                        || block_ids.contains(&conn.from)
                        || block_ids.contains(&conn.to)
                    {
                        if let Some(el) = document.get_element_by_id(&format!("conn-{}-{}", conn.from, conn.to)) {
                            if let Ok(path_el) = el.dyn_into::<Element>() {
                                connections.insert((conn.from, conn.to), path_el);
                            }
                        }
                    }
                }
                for (key, elem) in connections {
                    editor_state.connection_elements.insert(key, elem);
                }
            }
        })
    };

    let handle_layout = {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        Callback::from(move |_| {
            let mut editor_state = editor_state_ref.borrow_mut();
            let connections = editor_state.connections.clone();
            layout(&mut editor_state.blocks, &connections);
            reset_layout_view(&mut editor_state);
            editor_state.pinch_distance = None;
            editor_state.pan_start = (0.0, 0.0);

            force_update.set(*force_update + 1);
        })
    };

    let handle_toggle_sidebar = {
        let sidebar_collapsed = sidebar_collapsed.clone();
        Callback::from(move |_| sidebar_collapsed.set(!*sidebar_collapsed))
    };

    let show_zoom_indicator = {
        let zoom_indicator_visible = zoom_indicator_visible.clone();
        let zoom_indicator_timeout = zoom_indicator_timeout.clone();
        Callback::from(move |()| {
            zoom_indicator_visible.set(true);
            if let Some(timeout) = zoom_indicator_timeout.borrow_mut().take() {
                timeout.cancel();
            }

            let zoom_indicator_visible = zoom_indicator_visible.clone();
            *zoom_indicator_timeout.borrow_mut() = Some(Timeout::new(ZOOM_INDICATOR_TIMEOUT_MS, move || {
                zoom_indicator_visible.set(false);
            }));
        })
    };

    let add_block_at_position = {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        let emit_sources_change = emit_sources_change.clone();
        Callback::from(move |(spec, position): BlockCreatePosition| {
            if !can_write_sources {
                return;
            }
            let mut editor_state = editor_state_ref.borrow_mut();
            let next_id = editor_state.next_id;
            editor_state
                .blocks
                .push(Block { position, ..create_block(next_id, spec.block_type, create_instance(&spec)) });
            editor_state.next_id += 1;
            drop(editor_state);

            force_update.set(*force_update + 1);
            emit_sources_change.emit(());
        })
    };

    let submit_canvas = {
        let on_sources_change = props.on_sources_change.clone();
        let selected_mixer = selected_source_mixer.clone();
        let save_in_flight = save_in_flight.clone();
        let save_progress = save_progress.clone();
        let config_ctx = config_ctx.clone();
        let editor_state_ref = editor_state_ref.clone();
        let services = services.clone();
        let translate = translate.clone();
        let is_dirty = is_dirty.clone();
        let edit_revision = edit_revision.clone();
        let saved_edit_revision = saved_edit_revision.clone();
        Callback::from(
            move |(sources_config, from_checkout, commit): (
                SourcesConfigDto,
                bool,
                Option<(BlockFormToken, BlockInstance)>,
            )|
                  -> Result<(), String> {
                if !can_write_sources {
                    return Err("You do not have permission to save Sources.".into());
                }
                if *save_in_flight.borrow() {
                    return Err("A Sources save is already in progress.".into());
                }
                validate_canvas_sources(&sources_config, config_ctx.config.as_deref())?;
                if let Some(on_sources_change) = &on_sources_change {
                    {
                        let mut editor = editor_state_ref.borrow_mut();
                        if let Some((token, instance)) = commit {
                            // The setup draft already holds the reviewed mix; mirror it on the Target in place.
                            editor.apply_block_form(token, instance);
                        } else if from_checkout {
                            let mut config = editor.loaded_config.as_deref().cloned().unwrap_or_default();
                            config.sources = sources_config.clone();
                            let mut graph = load_editor_graph(Rc::new(config));
                            layout(&mut graph.blocks, &graph.connections);
                            editor.replace_graph(graph);
                        }
                    }
                    if from_checkout {
                        selected_mixer.set(None);
                    }
                    on_sources_change.emit(Ok(sources_config));
                    return Ok(());
                }
                let revision = editor_state_ref.borrow().source_revision.clone();
                if revision.is_none() {
                    return Err("Reload Sources before saving: the file revision is missing.".into());
                }
                let selected_mixer = selected_mixer.clone();
                let services = services.clone();
                let translate = translate.clone();
                let is_dirty = is_dirty.clone();
                let edit_revision = edit_revision.clone();
                let saved_revision = *edit_revision.borrow();
                let saved_edit_revision = saved_edit_revision.clone();
                let editor_state_ref = editor_state_ref.clone();
                let providers = sources_config.provider.clone();
                let save_in_flight = save_in_flight.clone();
                let save_progress = save_progress.clone();
                *save_in_flight.borrow_mut() = true;
                save_progress.force_update();
                wasm_bindgen_futures::spawn_local(async move {
                    match services.config.save_sources(sources_config, revision.clone()).await {
                        Ok(accepted_revision) => {
                            let accepted = {
                                let mut editor = editor_state_ref.borrow_mut();
                                // The reviewed mix is part of what the server accepted, not a new edit.
                                if let Some((token, instance)) = commit {
                                    editor.apply_block_form(token, instance);
                                }
                                editor.accept_saved_sources(revision.as_deref(), accepted_revision, providers)
                            };
                            if accepted {
                                *saved_edit_revision.borrow_mut() = saved_revision;
                                // Preserve the dirty flag if the editor changed while the save was in flight.
                                if *edit_revision.borrow() == saved_revision {
                                    is_dirty.set(false);
                                }
                            }
                            if from_checkout {
                                services.config.get_server_config().await;
                                selected_mixer.set(None);
                            }
                            services.toastr.success(translate.t("MESSAGES.SAVE.SOURCES_CONFIG.SUCCESS"));
                        }
                        Err(err) => services.toastr.error(err.to_string()),
                    }
                    *save_in_flight.borrow_mut() = false;
                    save_progress.force_update();
                });
                Ok(())
            },
        )
    };

    let handle_save = {
        let editor_state_ref = editor_state_ref.clone();
        let services = services.clone();
        let submit_canvas = submit_canvas.clone();
        Callback::from(move |()| {
            let sources = editor_state_to_sources_config(&editor_state_ref.borrow());
            if let Err(error) = sources.and_then(|sources| submit_canvas.emit((sources, false, None))) {
                services.toastr.error(error);
            }
        })
    };

    let save_reviewed_mixer = {
        let editor_state_ref = editor_state_ref.clone();
        Callback::from(move |(selection, definition): (MixerCheckoutSelection, MixerDto)| {
            let (sources, commit) = {
                let mut editor = editor_state_ref.borrow_mut();
                if editor.source_revision != selection.source_revision {
                    return Err("The Source file changed since checkout opened. Reopen the Mixer before saving.".into());
                }
                if selection.target_block.is_some() {
                    let (sources, commit) = mixer_target_save(&mut editor, &selection, &definition)?;
                    (sources, Some(commit))
                } else {
                    (canvas_save_with_mixer(&editor, &selection.draft_id, &definition)?, None)
                }
            };
            submit_canvas.emit((sources, true, commit))
        })
    };

    let perform_confirm_save = {
        let confirm = dialog.clone();
        let on_save = handle_save.clone();
        let translator = translate.clone();
        Callback::from(move |()| {
            let confirm = confirm.clone();
            let on_save = on_save.clone();
            let translator = translator.clone();
            spawn_local(async move {
                let result = confirm.confirm(&translator.t("MESSAGES.CONFIRM_SOURCES_SAVE")).await;
                if result == DialogResult::Ok {
                    on_save.emit(());
                }
            });
        })
    };

    let handle_confirm_save = {
        let perform_confirm_save = perform_confirm_save.clone();
        Callback::from(move |_s: String| {
            perform_confirm_save.emit(());
        })
    };

    // Save changes shortcut (Ctrl/Cmd+S)
    {
        let perform_confirm_save = perform_confirm_save.clone();
        let show_save_button = props.show_save_button;
        let mixer_open = selected_source_mixer.is_some();
        use_key_down((can_write_sources, show_save_button, mixer_open), move |event: &KeyboardEvent| {
            if !can_write_sources || !show_save_button || mixer_open {
                return;
            }
            if event.key().eq_ignore_ascii_case("s") && (event.ctrl_key() || event.meta_key()) {
                event.prevent_default();
                perform_confirm_save.emit(());
            }
        });
    }

    // ----------------- Drag Start from Sidebar -----------------
    let handle_drag_start = {
        let editor_state_ref = editor_state_ref.clone();
        let cursor_grabbing = cursor_grabbing.clone();
        Callback::from(move |e: DragEvent| {
            if !can_write_sources {
                return;
            }
            editor_state_ref.borrow_mut().selection.reset_selection();
            if let Some(target) = e.target_dyn_into::<HtmlElement>() {
                let Some(block_type) =
                    target.get_attribute("data-block-type").as_deref().and_then(BlockType::from_tile_name)
                else {
                    return;
                };
                let spec = match target.get_attribute("data-plugin") {
                    Some(plugin_id) => BlockSpec::with_plugin(block_type, &plugin_id),
                    None => BlockSpec::of(block_type),
                };
                if let Some(data_transfer) = e.data_transfer() {
                    let _ = data_transfer.set_data("text/plain", &spec.to_drag_data());
                }
                // Store mouse offset inside the element
                let rect = target.get_bounding_client_rect();
                let offset_x = e.client_x() as f32 - rect.left() as f32;
                let offset_y = e.client_y() as f32 - rect.top() as f32;
                editor_state_ref.borrow_mut().drag.sidebar_drag_offset = (offset_x, offset_y);
                cursor_grabbing.set(true);
            }
        })
    };

    // ----------------- Drop on Canvas -----------------
    let handle_drop = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let cursor_grabbing = cursor_grabbing.clone();
        let add_block_at_position = add_block_at_position.clone();

        Callback::from(move |e: DragEvent| {
            if !can_write_sources {
                return;
            }
            e.prevent_default();
            e.stop_propagation();
            cursor_grabbing.set(false);
            if let Some(canvas) = canvas_ref.cast::<HtmlElement>() {
                if let Some(data_transfer) = e.data_transfer() {
                    if let Ok(data) = data_transfer.get_data("text/plain") {
                        let rect = canvas.get_bounding_client_rect();
                        let mouse_x = e.client_x() as f32 - rect.left() as f32;
                        let mouse_y = e.client_y() as f32 - rect.top() as f32;
                        let ((canvas_ox, canvas_oy), (offset_x, offset_y)) = {
                            let editor_state = editor_state_ref.borrow();
                            (editor_state.canvas_offset, editor_state.drag.sidebar_drag_offset)
                        };

                        let Some(spec) = BlockSpec::from_drag_data(&data) else { return };
                        add_block_at_position
                            .emit((spec, (mouse_x - offset_x - canvas_ox, mouse_y - offset_y - canvas_oy)));
                    }
                }
            }
        })
    };

    let handle_drag_over = Callback::from(|e: DragEvent| {
        e.prevent_default();
        e.stop_propagation();
    });
    let handle_drag_end = {
        let cursor_grabbing = cursor_grabbing.clone();
        Callback::from(move |e: DragEvent| {
            cursor_grabbing.set(false);
            e.prevent_default();
            e.stop_propagation();
        })
    };

    let handle_add_sidebar_block = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let add_block_at_position = add_block_at_position.clone();
        let sidebar_collapsed = sidebar_collapsed.clone();
        let is_mobile = is_mobile.clone();

        Callback::from(move |spec: BlockSpec| {
            let position = if let Some(canvas) = canvas_ref.cast::<HtmlElement>() {
                let rect = canvas.get_bounding_client_rect();
                let (canvas_offset, zoom_factor) = {
                    let editor_state = editor_state_ref.borrow();
                    (editor_state.canvas_offset, editor_state.zoom_factor)
                };
                let block_height = BLOCK_HEIGHT + BLOCK_HEADER_HEIGHT + BLOCK_PORT_HEIGHT;
                world_from_screen(
                    ((rect.width() as f32 - BLOCK_WIDTH) / 2.0, (rect.height() as f32 - block_height) / 2.0),
                    canvas_offset,
                    zoom_factor,
                )
            } else {
                (0.0, 0.0)
            };

            add_block_at_position.emit((spec, position));
            if *is_mobile {
                sidebar_collapsed.set(true);
            }
        })
    };

    // ----------------- Connection logic -----------------
    let handle_connection_start = {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        Callback::from(move |from_id: BlockId| {
            if !can_write_sources {
                return;
            }
            let pending_line = {
                let editor_state = editor_state_ref.borrow();
                if let Some(block) = editor_state.get_block(from_id) {
                    let (canvas_ox, canvas_oy) = editor_state.canvas_offset;
                    let zoom_factor = editor_state.zoom_factor;
                    let x = (block.position.0 * zoom_factor) + (BLOCK_WIDTH * zoom_factor) + canvas_ox;
                    let y = (block.position.1 * zoom_factor) + (BLOCK_MIDDLE_Y * zoom_factor) + canvas_oy;
                    Some(((x, y), (x, y)))
                } else {
                    None
                }
            };
            {
                let mut editor_state = editor_state_ref.borrow_mut();
                editor_state.pending_connection = Some(from_id);
                editor_state.pending_line = pending_line;
                editor_state.pending_line_element = None;
            }
            if pending_line.is_some() {
                // Render once so ports + pending line are present in DOM.
                force_update.set(*force_update + 1);
            }
        })
    };

    let handle_connection_drop = {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        let emit_sources_change = emit_sources_change.clone();
        Callback::from(move |to_id: BlockId| {
            if !can_write_sources {
                return;
            }
            let mut changed = false;
            let pending_connection = editor_state_ref.borrow().pending_connection;
            if let Some(from_id) = pending_connection {
                if from_id != to_id {
                    if let (Some(from_block), Some(to_block)) = {
                        let editor_state = editor_state_ref.borrow();
                        (editor_state.get_block(from_id).cloned(), editor_state.get_block(to_id).cloned())
                    } {
                        // Check connection rules before adding
                        let connection = {
                            let editor_state = editor_state_ref.borrow();
                            if can_connect(&from_block, &to_block, &editor_state.connections, &editor_state.blocks) {
                                Some(Connection { from: from_id, to: to_id })
                            } else {
                                None
                            }
                        };
                        if let Some(con) = connection {
                            editor_state_ref.borrow_mut().connections.push(con);
                            changed = true;
                        }
                    }
                }
            }
            {
                editor_state_ref.borrow_mut().clear_pending();
                force_update.set(*force_update + 1);
            }
            if changed {
                emit_sources_change.emit(());
            }
        })
    };

    // ----------------- Drag block logic  -----------------
    let start_block_drag_action = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let cursor_grabbing = cursor_grabbing.clone();

        move |block_id: BlockId, client_x: f32, client_y: f32, ctrl_key: bool| {
            if !can_write_sources || editor_state_ref.borrow().pending_line.is_some() {
                return;
            }
            if let Some(canvas) = canvas_ref.cast::<HtmlElement>() {
                cursor_grabbing.set(true);
                let rect = canvas.get_bounding_client_rect();
                let canvas_x = client_x - rect.left() as f32;
                let canvas_y = client_y - rect.top() as f32;

                let mut editor_state = editor_state_ref.borrow_mut();
                start_block_drag(&mut editor_state, block_id, (canvas_x, canvas_y), ctrl_key);
            }
        }
    };

    let handle_block_mouse_down = {
        let start_block_drag_action = start_block_drag_action.clone();
        Callback::from(move |(block_id, e): (BlockId, MouseEvent)| {
            e.prevent_default();
            e.stop_propagation();
            start_block_drag_action(block_id, e.client_x() as f32, e.client_y() as f32, e.ctrl_key());
        })
    };

    let handle_block_touch_start = {
        let start_block_drag_action = start_block_drag_action;
        Callback::from(move |(block_id, e): (BlockId, TouchEvent)| {
            e.stop_propagation();
            if let Some(touch) = e.touches().item(0) {
                start_block_drag_action(block_id, touch.client_x() as f32, touch.client_y() as f32, false);
            }
        })
    };

    // ----------------- Canvas mouse down (start panning or marquee selection) -----------------
    let handle_canvas_mouse_down = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let cursor_grabbing = cursor_grabbing.clone();

        Callback::from(move |e: MouseEvent| {
            let mouse_button = e.button();
            if mouse_button != 0 && mouse_button != 2 {
                return;
            }
            if is_canvas_background(
                e.target_dyn_into::<web_sys::Element>().as_ref(),
                canvas_ref.cast::<web_sys::Element>().as_ref(),
            ) {
                e.prevent_default();
                e.stop_propagation();
                let mut editor_state = editor_state_ref.borrow_mut();
                if e.button() == 0 {
                    // left button
                    if editor_state.selection.is_selecting {
                        editor_state.selection.reset_selection();
                    } else if let Some(rect_el) = canvas_ref.cast::<HtmlElement>() {
                        // selection area mode
                        let rect = rect_el.get_bounding_client_rect();
                        let mouse_x = e.client_x() as f32 - rect.left() as f32;
                        let mouse_y = e.client_y() as f32 - rect.top() as f32;
                        if e.ctrl_key() {
                            editor_state.selection.with_selecting_start_and_rect(
                                true,
                                (mouse_x, mouse_y),
                                Some((mouse_x, mouse_y, 0.0, 0.0)),
                            );
                        } else {
                            editor_state.selection.with_selecting_start_rect_and_clear_blocks(
                                true,
                                (mouse_x, mouse_y),
                                Some((mouse_x, mouse_y, 0.0, 0.0)),
                            );
                        }
                    }
                } else if e.button() == 2 {
                    // right button panning
                    start_canvas_pan(&mut editor_state, e.client_x() as f32, e.client_y() as f32);
                    cursor_grabbing.set(true);
                }
            }
        })
    };

    let move_blocks = {
        let editor_state_ref = editor_state_ref.clone();
        Callback::from(move |(mouse_x, mouse_y, offset, initial_positions): MoveBlockParams| {
            {
                let to_collect: HashSet<BlockId> = initial_positions.iter().map(|(block_id, _)| *block_id).collect();
                collect_block_elements.emit(to_collect);
            }

            let mut moved_block_ids = HashSet::new();
            let (anchor_x, anchor_y) = offset;
            let dx = mouse_x - anchor_x;
            let dy = mouse_y - anchor_y;

            let mut editor_state = editor_state_ref.borrow_mut();
            let zoom_factor = editor_state.zoom_factor;
            for (id, (ix, iy)) in initial_positions {
                if let Some(b) = editor_state.get_block_mut(id) {
                    b.position = (ix + (dx / zoom_factor), iy + (dy / zoom_factor));
                    moved_block_ids.insert(b.id);
                }
            }

            if !moved_block_ids.is_empty() {
                let (canvas_ox, canvas_oy) = editor_state.canvas_offset;
                let zoom_factor = editor_state.zoom_factor;

                for block_id in &moved_block_ids {
                    if let Some(div) = editor_state.block_elements.get(block_id) {
                        if let Some(block) = editor_state.get_block(*block_id) {
                            let (x, y) = screen_from_world(block.position, (canvas_ox, canvas_oy), zoom_factor);
                            let _ = div.style().set_property(
                                "transform",
                                &format!("translate3d({x}px,{y}px, 0) scale({zoom_factor})"),
                            );
                            let _ = div.style().set_property("transform-origin", "top left");
                        }
                    }
                }

                let mut move_connections = HashMap::<(BlockId, BlockId), (BlockId, BlockId)>::new();
                for conn in &editor_state.connections {
                    if moved_block_ids.contains(&conn.from) || moved_block_ids.contains(&conn.to) {
                        move_connections.insert((conn.from, conn.to), (conn.from, conn.to));
                    }
                }
                let update_delete_circles = !editor_state.is_panning;
                let document = if update_delete_circles { window().and_then(|w| w.document()) } else { None };
                for (from, to) in move_connections.values() {
                    if let Some(path_el) = editor_state.connection_elements.get(&(*from, *to)) {
                        if let (Some(from_block), Some(to_block)) =
                            (&editor_state.get_block(*from), &editor_state.get_block(*to))
                        {
                            let (d, (fx, fy, tx, ty)) =
                                update_connection(canvas_ox, canvas_oy, zoom_factor, from_block, to_block);
                            let _ = path_el.set_attribute("d", &d);
                            if update_delete_circles {
                                if let Some(doc) = &document {
                                    if let Some(circle_el) = doc.get_element_by_id(&format!("conn-del-{from}-{to}")) {
                                        let mid_x = f32::midpoint(fx, tx);
                                        let mid_y = f32::midpoint(fy, ty);
                                        let _ = circle_el.set_attribute("cx", &mid_x.to_string());
                                        let _ = circle_el.set_attribute("cy", &mid_y.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        })
    };

    // ----------------- Mouse move for pending line, block drag, canvas panning, marquee update -----------------
    let handle_canvas_mouse_move = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let last_frame = RefCell::new(0.0);
        let move_blocks = move_blocks.clone();
        let force_update = force_update.clone();

        Callback::from(move |e: MouseEvent| {
            let now = web_sys::js_sys::Date::now();
            if now - *last_frame.borrow() < 16.0 {
                return;
            }
            *last_frame.borrow_mut() = now;
            let mut needs_render = false;

            let client_x = e.client_x();
            let client_y = e.client_y();

            let is_panning = { editor_state_ref.borrow().is_panning };

            if is_panning {
                let move_params = pan_canvas(&mut editor_state_ref.borrow_mut(), client_x as f32, client_y as f32);
                // Keep panning smooth by moving already-rendered nodes directly.
                move_blocks.emit(move_params);
                return;
            }

            if let Some(canvas) = canvas_ref.cast::<HtmlElement>() {
                let rect = canvas.get_bounding_client_rect();
                let mouse_x = client_x as f32 - rect.left() as f32;
                let mouse_y = client_y as f32 - rect.top() as f32;

                {
                    let mut editor_state = editor_state_ref.borrow_mut();
                    // Pending line snap
                    if let Some(((from_x, from_y), _)) = editor_state.pending_line {
                        let mut snapped = (mouse_x, mouse_y);
                        let (canvas_ox, canvas_oy) = editor_state.canvas_offset;
                        let zoom_factor = editor_state.zoom_factor;
                        for block in &editor_state.blocks {
                            if let Some(port_snap) = compute_port_snap_distance(
                                block.position,
                                mouse_x,
                                mouse_y,
                                canvas_ox,
                                canvas_oy,
                                zoom_factor,
                            ) {
                                snapped = port_snap;
                                break;
                            }
                        }
                        editor_state.pending_line = Some(((from_x, from_y), snapped));
                        if editor_state.pending_line_element.is_none() {
                            if let Some(window) = web_sys::window() {
                                if let Some(document) = window.document() {
                                    if let Some(el) = document.get_element_by_id(PENDING_LINE) {
                                        editor_state.pending_line_element = Some(el);
                                    }
                                }
                            }
                        }
                        if let Some(line_el) = editor_state.pending_line_element.as_ref() {
                            let _ = update_pending_line(line_el, (from_x, from_y), snapped);
                        } else {
                            // Fallback for rare cases where pending line was not yet in DOM.
                            needs_render = true;
                        }
                    }
                }

                let (is_selecting, selection_start, canvas_offset, zoom_factor) = {
                    let editor_state = editor_state_ref.borrow();
                    (
                        editor_state.selection.is_selecting,
                        editor_state.selection.selection_start,
                        editor_state.canvas_offset,
                        editor_state.zoom_factor,
                    )
                };

                if is_selecting {
                    let (x, y, w, h) = compute_normalized_selection_rect(selection_start, mouse_x, mouse_y);
                    let ctrl_key = e.ctrl_key();

                    // Update selected_blocks: block intersects rect?
                    let selected_blocks: Vec<BlockId> = {
                        editor_state_ref
                            .borrow()
                            .blocks
                            .iter()
                            .filter(|b| b.intersects_rect((x, y), (x + w, y + h), canvas_offset, zoom_factor))
                            .map(|b| b.id)
                            .collect()
                    };

                    {
                        let mut editor_state = editor_state_ref.borrow_mut();
                        if !ctrl_key {
                            editor_state.selection.selected_blocks.clear();
                        }
                        editor_state.selection.selected_blocks.extend(selected_blocks);

                        editor_state.selection.selection_rect = Some((x, y, w, h));
                        if editor_state.selection.select_rect_elem.is_none() {
                            if let Some(window) = web_sys::window() {
                                if let Some(document) = window.document() {
                                    if let Some(el) = document.get_element_by_id(SELECTION_RECT) {
                                        editor_state.selection.select_rect_elem = Some(el);
                                    }
                                }
                            }
                        }
                        if let Some(rect) = &editor_state.selection.select_rect_elem {
                            let _ = update_selection_rect(rect, x, y, w, h);
                        }
                    }
                }

                // Bind first: an if-let scrutinee temporary would keep the borrow alive
                // across move_blocks.emit, which needs borrow_mut.
                let move_params = compute_drag_move_params(&editor_state_ref.borrow(), mouse_x, mouse_y);
                if let Some(move_it) = move_params {
                    move_blocks.emit(move_it);
                    // Drag updates are applied directly to DOM for smoothness.
                    // Avoid full re-render on every mouse move while dragging blocks.
                    if !needs_render {
                        return;
                    }
                }
                if needs_render {
                    force_update.set(*force_update + 1);
                }
            }
        })
    };

    let end_active_interaction = {
        let editor_state_ref = editor_state_ref.clone();
        let cursor_grabbing = cursor_grabbing.clone();
        let force_update = force_update.clone();
        Rc::new(move || {
            let mut editor_state = editor_state_ref.borrow_mut();
            let had_active_interaction = clear_active_interaction(&mut editor_state);
            cursor_grabbing.set(false);
            if had_active_interaction {
                force_update.set(*force_update + 1);
            }
        })
    };

    let handle_canvas_mouse_up = {
        let end_active_interaction = end_active_interaction.clone();
        Callback::from(move |_e: MouseEvent| end_active_interaction())
    };

    let handle_canvas_touch_start = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let cursor_grabbing = cursor_grabbing.clone();
        let show_zoom_indicator = show_zoom_indicator.clone();

        Callback::from(move |e: TouchEvent| {
            if e.touches().length() == 2 {
                if let (Some(first), Some(second)) = (e.touches().item(0), e.touches().item(1)) {
                    e.stop_propagation();
                    let dx = second.client_x() as f32 - first.client_x() as f32;
                    let dy = second.client_y() as f32 - first.client_y() as f32;
                    let distance = (dx * dx + dy * dy).sqrt();
                    let mut editor_state = editor_state_ref.borrow_mut();
                    editor_state.selection.reset_selection();
                    editor_state.is_panning = false;
                    editor_state.drag.reset_dragging();
                    editor_state.pinch_distance = Some(distance);
                    cursor_grabbing.set(false);
                    show_zoom_indicator.emit(());
                }
                return;
            }
            if is_canvas_background(
                e.target_dyn_into::<web_sys::Element>().as_ref(),
                canvas_ref.cast::<web_sys::Element>().as_ref(),
            ) {
                if let Some(touch) = e.touches().item(0) {
                    e.stop_propagation();
                    let mut editor_state = editor_state_ref.borrow_mut();
                    start_canvas_pan(&mut editor_state, touch.client_x() as f32, touch.client_y() as f32);
                    cursor_grabbing.set(true);
                }
            }
        })
    };

    let handle_canvas_touch_move = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let last_frame = RefCell::new(0.0);
        let move_blocks = move_blocks.clone();
        let force_update = force_update.clone();
        let show_zoom_indicator = show_zoom_indicator.clone();

        Callback::from(move |e: TouchEvent| {
            let now = web_sys::js_sys::Date::now();
            if now - *last_frame.borrow() < 16.0 {
                return;
            }
            *last_frame.borrow_mut() = now;

            if e.touches().length() == 2 {
                if let (Some(first), Some(second), Some(canvas)) =
                    (e.touches().item(0), e.touches().item(1), canvas_ref.cast::<HtmlElement>())
                {
                    e.stop_propagation();
                    let rect = canvas.get_bounding_client_rect();
                    let mid_x = ((first.client_x() + second.client_x()) as f32 / 2.0) - rect.left() as f32;
                    let mid_y = ((first.client_y() + second.client_y()) as f32 / 2.0) - rect.top() as f32;
                    let dx = second.client_x() as f32 - first.client_x() as f32;
                    let dy = second.client_y() as f32 - first.client_y() as f32;
                    let distance = (dx * dx + dy * dy).sqrt();
                    let mut editor_state = editor_state_ref.borrow_mut();
                    let previous_distance = editor_state.pinch_distance.unwrap_or(distance);
                    if previous_distance > 0.0 {
                        let next_zoom = editor_state.zoom_factor * (distance / previous_distance);
                        if apply_zoom_at_screen_point(&mut editor_state, next_zoom, (mid_x, mid_y)) {
                            show_zoom_indicator.emit(());
                            force_update.set(*force_update + 1);
                        }
                    }
                    editor_state.pinch_distance = Some(distance);
                }
                return;
            }

            if let Some(touch) = e.touches().item(0) {
                let client_x = touch.client_x() as f32;
                let client_y = touch.client_y() as f32;

                let is_panning = editor_state_ref.borrow().is_panning;
                if is_panning {
                    e.stop_propagation();
                    let move_params = pan_canvas(&mut editor_state_ref.borrow_mut(), client_x, client_y);
                    move_blocks.emit(move_params);
                } else if editor_state_ref.borrow().drag.block_id.is_some() {
                    e.stop_propagation();

                    if let Some(canvas) = canvas_ref.cast::<HtmlElement>() {
                        let rect = canvas.get_bounding_client_rect();
                        let touch_x = client_x - rect.left() as f32;
                        let touch_y = client_y - rect.top() as f32;

                        let move_params = compute_drag_move_params(&editor_state_ref.borrow(), touch_x, touch_y);
                        if let Some(move_it) = move_params {
                            move_blocks.emit(move_it);
                        } else {
                            force_update.set(*force_update + 1);
                        }
                    }
                }
            }
        })
    };

    let handle_canvas_touch_end = {
        let end_active_interaction = end_active_interaction.clone();
        Callback::from(move |_e: TouchEvent| end_active_interaction())
    };

    let handle_canvas_wheel = {
        let editor_state_ref = editor_state_ref.clone();
        let canvas_ref = canvas_ref.clone();
        let move_blocks = move_blocks.clone();
        let force_update = force_update.clone();
        let show_zoom_indicator = show_zoom_indicator.clone();
        Callback::from(move |e: WheelEvent| {
            e.prevent_default();
            e.stop_propagation();
            let mut editor_state = editor_state_ref.borrow_mut();

            if e.ctrl_key() {
                if let Some(canvas) = canvas_ref.cast::<HtmlElement>() {
                    let rect = canvas.get_bounding_client_rect();
                    let anchor = (e.client_x() as f32 - rect.left() as f32, e.client_y() as f32 - rect.top() as f32);
                    let delta = if e.delta_y() < 0.0 { 0.05 } else { -0.05 };
                    let next_zoom = editor_state.zoom_factor + delta;
                    if apply_zoom_at_screen_point(&mut editor_state, next_zoom, anchor) {
                        show_zoom_indicator.emit(());
                        drop(editor_state);
                        force_update.set(*force_update + 1);
                    }
                    return;
                }
            }

            let delta_y = e.delta_y() as f32;
            let (canvas_ox, canvas_oy) = editor_state.canvas_offset;
            editor_state.canvas_offset = (canvas_ox, canvas_oy - delta_y);

            let initial_positions: Vec<(BlockId, Position)> =
                editor_state.blocks.iter().map(|b| (b.id, b.position)).collect();

            // Use the move_blocks logic to update current positions in the DOM for smoothness
            drop(editor_state);
            move_blocks.emit((0.0, 0.0, (0.0, 0.0), initial_positions));
        })
    };

    // Ensure interaction state is cleaned up even when mouseup or touchend/touchcancel happens outside the canvas.
    {
        let end_active_interaction = end_active_interaction.clone();
        use_effect(move || {
            let handler = Closure::wrap(Box::new(move |_event: web_sys::Event| {
                end_active_interaction();
            }) as Box<dyn FnMut(_)>);

            const EVENTS: [&str; 3] = ["mouseup", "touchend", "touchcancel"];
            if let Some(browser_window) = window() {
                for event_name in EVENTS {
                    let _ =
                        browser_window.add_event_listener_with_callback(event_name, handler.as_ref().unchecked_ref());
                }
            }

            move || {
                if let Some(browser_window) = window() {
                    for event_name in EVENTS {
                        let _ = browser_window
                            .remove_event_listener_with_callback(event_name, handler.as_ref().unchecked_ref());
                    }
                }
            }
        });
    }

    let handle_canvas_right_click = {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        Callback::from(move |e: MouseEvent| {
            e.prevent_default(); // prevent default browser context menu
            e.stop_propagation();
            let had_pending = {
                let editor_state = editor_state_ref.borrow();
                editor_state.pending_connection.is_some() || editor_state.pending_line.is_some()
            };
            editor_state_ref.borrow_mut().clear_pending();
            if had_pending {
                force_update.set(*force_update + 1);
            }
        })
    };

    // ----------------- Delete handlers -----------------
    let handle_toggle_delete_mode = {
        let delete_mode = delete_mode.clone();
        Callback::from(move |_| {
            if can_write_sources {
                delete_mode.set(!*delete_mode);
            }
        })
    };

    // Deleting a Block means updating the following block ids,
    // because a BlockId is the index in the blocks list.
    let handle_delete_block = {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        let emit_sources_change = emit_sources_change.clone();
        let edit_mode = edit_mode.clone();
        Callback::from(move |block_id: BlockId| {
            if !can_write_sources {
                return;
            }
            let mut editor_state = editor_state_ref.borrow_mut();
            let changed = editor_state.remove_block(block_id);
            editor_state.selection.with_cleared_blocks(block_id);
            drop(editor_state);
            force_update.set(*force_update + 1);
            if changed {
                edit_mode.set(EditMode::Inactive);
                emit_sources_change.emit(());
            }
        })
    };

    let handle_delete_connection = {
        let editor_state_ref = editor_state_ref.clone();
        let force_update = force_update.clone();
        let emit_sources_change = emit_sources_change.clone();
        Callback::from(move |(from, to): (BlockId, BlockId)| {
            if !can_write_sources {
                return;
            }
            let mut editor_state = editor_state_ref.borrow_mut();
            let before_connections = editor_state.connections.len();
            editor_state.connections.retain(|c| !(c.from == from && c.to == to));
            let changed = before_connections != editor_state.connections.len();
            drop(editor_state);
            force_update.set(*force_update + 1);
            if changed {
                emit_sources_change.emit(());
            }
        })
    };

    let get_port_status = {
        |block: &Block| {
            if let Some(from_id) = editor_state_ref.borrow().pending_connection {
                let editor_state = editor_state_ref.borrow();
                if let Some(from_block) = editor_state.get_block(from_id) {
                    return if can_connect(from_block, block, &editor_state.connections, &editor_state.blocks) {
                        PortStatus::Valid
                    } else {
                        PortStatus::Invalid
                    };
                }
            }
            PortStatus::Inactive
        }
    };

    let form_changed = {
        let editor_state_ref = editor_state_ref.clone();
        let emit_sources_change = emit_sources_change.clone();
        Callback::from(move |(token, instance)| {
            if !can_write_sources {
                return;
            }
            let applied = editor_state_ref.borrow_mut().apply_block_form(token, instance);
            if applied {
                emit_sources_change.emit(());
            }
        })
    };

    let target_bouquet = use_state(|| Option::<String>::None);
    let bouquet_revision = use_state(|| 0_u64);

    let open_target_bouquet = {
        let target_bouquet = target_bouquet.clone();
        Callback::from(move |target_name: String| target_bouquet.set(Some(target_name)))
    };

    let close_target_bouquet = {
        let target_bouquet = target_bouquet.clone();
        let bouquet_revision = bouquet_revision.clone();
        Callback::from(move |()| {
            target_bouquet.set(None);
            bouquet_revision.set(bouquet_revision.wrapping_add(1));
        })
    };

    let handle_block_edit = {
        let edit_mode_set = edit_mode.clone();
        let open_mixer = selected_source_mixer.clone();
        let save_in_flight = save_in_flight.clone();
        let services = services.clone();
        let translate = translate.clone();
        let editor_state_ref = editor_state_ref.clone();
        Callback::from(move |block_id: BlockId| {
            if *save_in_flight.borrow() {
                return;
            }
            let mut editor_state = editor_state_ref.borrow_mut();
            let Some(block) = editor_state.get_block(block_id).cloned() else { return };
            match &block.instance {
                // A Mixer saved by the previous format is preserved as is until it is recreated.
                BlockInstance::Mixer { .. } => {
                    services.toastr.warning(translate.t("MIXER_CHECKOUT.LEGACY_FORMAT"));
                }
                BlockInstance::Target(target) if target.mix.is_some() => {
                    match mixer_target_selection(&editor_state, block_id) {
                        Ok(selection) => open_mixer.set(Some(selection)),
                        Err(error) => services.toastr.error(error),
                    }
                }
                _ => {
                    edit_mode_set.set(EditMode::Active(block, editor_state.form_token(block_id)));
                    editor_state.selection.reset_selection();
                }
            }
        })
    };

    let editor_context = SourceEditorContext {
        on_form_change: form_changed,
        allow_write: can_write_sources,
        open_target_bouquet,
        selected_source_mixer: selected_source_mixer.clone(),
        save_reviewed_mixer,
        open_target_options: {
            let edit_mode_set = edit_mode.clone();
            let editor_state_ref = editor_state_ref.clone();
            Callback::from(move |block_id: BlockId| {
                let mut editor_state = editor_state_ref.borrow_mut();
                let Some(block) = editor_state.get_block(block_id).cloned() else { return };
                edit_mode_set.set(EditMode::Active(block, editor_state.form_token(block_id)));
                editor_state.selection.reset_selection();
            })
        },
        saving_sources: *save_in_flight.borrow(),
        close_source_mixer: {
            let selected = selected_source_mixer.clone();
            let save_in_flight = save_in_flight.clone();
            Callback::from(move |()| {
                if !*save_in_flight.borrow() {
                    selected.set(None);
                }
            })
        },
        bouquet_revision: *bouquet_revision,
        output_curation_managed: match &*edit_mode {
            EditMode::Active(block, _) => output_has_target_curation(&editor_state_ref.borrow(), block.id),
            EditMode::Inactive => false,
        },
        edit_mode: edit_mode.clone(),
    };

    let edited_block_id = match *edit_mode {
        EditMode::Inactive => 0,
        EditMode::Active(ref b, _) => b.id,
    };
    let grabbed = *cursor_grabbing;

    let editor_state = editor_state_ref.borrow();
    let ((canvas_off_x, canvas_off_y), zoom_factor, pending_line) = {
        let canvas_offset = editor_state.canvas_offset; // Apply virtual canvas offset
        (canvas_offset, editor_state.zoom_factor, editor_state.pending_line)
    };
    let (selected_input_blocks, selected_target_blocks, selected_output_blocks) = {
        let mut inputs = HashSet::<BlockId>::new();
        let mut targets = HashSet::<BlockId>::new();
        let mut outputs = HashSet::<BlockId>::new();
        for selected_id in &editor_state.selection.selected_blocks {
            if let Some(block) = editor_state.get_block(*selected_id) {
                if block.block_type.is_input() {
                    inputs.insert(*selected_id);
                } else if block.block_type.is_target() {
                    targets.insert(*selected_id);
                } else if block.block_type.is_output() {
                    outputs.insert(*selected_id);
                }
            }
        }
        (inputs, targets, outputs)
    };
    let render_block = |b: &Block| {
        let port_status = get_port_status(b);
        let mut shifted_block = b.clone();
        let block_id = shifted_block.id;
        shifted_block.position = screen_from_world(b.position, (canvas_off_x, canvas_off_y), zoom_factor);
        let is_block_selected = editor_state.selection.selected_blocks.contains(&block_id);
        let (plugin_label, plugin_issue) = match block_plugin_id(b) {
            Some(plugin_id) => (
                plugin_block_label(plugin_ui.as_ref(), plugin_id),
                plugin_ref_issue(plugin_ui.as_ref(), plugin_id).map(|issue| plugin_issue_text(&translate, &issue)),
            ),
            None => (None, None),
        };
        html! {
            <BlockView
                key={block_id}
                block={shifted_block}
                zoom_factor={zoom_factor}
                edited={edited_block_id == block_id}
                selected={is_block_selected}
                delete_mode={*delete_mode}
                delete_block={handle_delete_block.clone()}
                port_status={port_status}
                on_edit={handle_block_edit.clone()}
                on_mouse_down={handle_block_mouse_down.clone()}
                on_touch_start={handle_block_touch_start.clone()}
                on_connection_drop={handle_connection_drop.clone()}
                on_connection_start={handle_connection_start.clone()}
                plugin_label={plugin_label}
                plugin_issue={plugin_issue}
                mixer_label={b.loaded_id.and_then(|id| editor_state.loaded_mixers.get(&id)).map(|mixer| mixer.name.clone())}
            />
        }
    };
    let zoom_percent = (zoom_factor * 100.0).round();

    // ----------------- Render -----------------
    html! {
        <ContextProvider<SourceEditorContext> context={editor_context}>
        <div class={classes!("tp__source-editor", if *is_mobile { "mobile" } else { "" })}>

            <div class="tp__source-editor__header tp__config-view__header" inert={selected_source_mixer.is_some()}>
                <h1>{ translate.t(LABEL_SOURCE_EDITOR) } </h1>
                <div class="tp__config-view__header-tools">
                </div>
                {
                    if props.show_save_button && services.auth.has_permission(Permission::SourceWrite) {
                        html! {
                            <TextButton name="sources_save"
                                class={ "secondary" }
                                disabled={*save_in_flight.borrow() || selected_source_mixer.is_some()}
                                icon={ "Save" }
                                title={ translate.t(LABEL_SAVE) }
                                onclick={handle_confirm_save.clone()}></TextButton>
                        }
                    } else {
                        html! {}
                    }
                }
            </div>
        <div class="tp__source-editor__content" inert={selected_source_mixer.is_some()}>
            <SourceEditorSidebar
                allow_write={can_write_sources}
                collapsed={*sidebar_collapsed}
                is_mobile={*is_mobile}
                delete_mode={*delete_mode}
                on_drag_start={handle_drag_start.clone()}
                on_add_block={handle_add_sidebar_block.clone()}
                on_toggle_sidebar={handle_toggle_sidebar.clone()}
                on_toggle_delete={handle_toggle_delete_mode.clone()}
                on_layout={handle_layout.clone()}
            />
            // Canvas
            <div class="tp__source-editor__canvas-wrapper">
            {
                if *zoom_indicator_visible {
                    html! {
                        <div class="tp__source-editor__zoom-indicator">{ format!("{zoom_percent:.0}%") }</div>
                    }
                } else {
                    html! {}
                }
            }
            <div
                ref={canvas_ref.clone()}
                class={classes!("tp__source-editor__canvas", "graph-paper-advanced",
                      if grabbed {"grabbed"} else {""},
                      if editor_state.selection.is_selecting {"selection_mode"} else {""})}
                ondrop={handle_drop.clone()}
                ondragend={handle_drag_end.clone()}
                ondragover={handle_drag_over.clone()}
                onmousemove={handle_canvas_mouse_move.clone()}
                onwheel={handle_canvas_wheel.clone()}
                onmousedown={handle_canvas_mouse_down.clone()}
                onmouseup={handle_canvas_mouse_up.clone()}
                ontouchstart={handle_canvas_touch_start.clone()}
                ontouchmove={handle_canvas_touch_move.clone()}
                ontouchend={handle_canvas_touch_end.clone()}
                ontouchcancel={handle_canvas_touch_end.clone()}
                oncontextmenu={handle_canvas_right_click.clone()}>

                // SVG for connections
                <svg class={classes!("tp__source-editor__connections",
                               if grabbed {"grabbed"} else {""},
                               if editor_state.selection.is_selecting {"selection_mode"} else {""})}>
                    for (c, d, from_x, from_y, to_x, to_y, connection_color) in editor_state
                        .connections
                        .iter()
                        .filter_map(|c| {
                            let from_block = editor_state.get_block(c.from)?;
                            let to_block = editor_state.get_block(c.to)?;
                            let (d, (from_x, from_y, to_x, to_y)) =
                                update_connection(canvas_off_x, canvas_off_y, zoom_factor, from_block, to_block);
                            let is_active_connection = selected_input_blocks.contains(&c.from)
                                || selected_target_blocks.contains(&c.from)
                                || selected_target_blocks.contains(&c.to)
                                || selected_output_blocks.contains(&c.to);
                            let connection_color = if is_active_connection {
                                "var(--source-editor-active-line-color)"
                            } else {
                                "var(--source-editor-line-color)"
                            };
                            Some((c, d, from_x, from_y, to_x, to_y, connection_color))
                        })
                    {
                        <g>
                            <path id={format!("conn-{}-{}", c.from, c.to)} d={d} stroke={connection_color} fill="transparent" stroke-width="2"/>
                            { if *delete_mode && !editor_state.is_panning {
                                let mid_x = f32::midpoint(from_x, to_x);
                                let mid_y = f32::midpoint(from_y, to_y);
                                let on_delete_connection = handle_delete_connection.clone();
                                html! {
                                    <circle id={format!("conn-del-{}-{}", c.from, c.to)} cx={mid_x.to_string()} cy={mid_y.to_string()} r="6" fill="var(--source-editor-delete-color)" class="clickable"
                                        onclick={
                                            let from = c.from;
                                            let to = c.to;
                                            Callback::from(move |_| on_delete_connection.emit((from, to)))
                                        }
                                    />
                                }
                            } else {
                                html!{}
                            } }
                        </g>
                    }

                    // Pending line straight
                    { if let Some(((x1, y1), (x2, y2))) = pending_line {
                        html! {
                            <line id={PENDING_LINE}
                                x1={x1.to_string()} y1={y1.to_string()}
                                x2={x2.to_string()} y2={y2.to_string()}
                                stroke="var(--source-editor-pending-line-color)"
                                stroke-width="2"
                                stroke-dasharray="4 2" />
                        }
                    } else { html!{} } }

                    // Selection rectangle overlay
                    <rect
                        id={SELECTION_RECT}
                        class="tp__source-editor__selection-rect-svg"
                        x="0"
                        y="0"
                        width="0"
                        height="0" />
                </svg>

                // Render blocks with canvas offset
                for b in editor_state.blocks.iter() {
                    { render_block(b) }
                }

                // The canvas block of the plugins that contribute a source editor tile.
                if plugin_ui.as_ref().is_some_and(|ui| ui.has_contributions(PluginSlotDto::SourceEditorTile)) {
                    <PluginTileView
                        position={screen_from_world(plugin_tile_origin(&editor_state.blocks), (canvas_off_x, canvas_off_y), zoom_factor)}
                        zoom_factor={zoom_factor}
                    />
                }
            </div>
            </div>
          </div>
          <SourceEditorForm />
          <SourceMixerPanel />
          if let Some(target_name) = target_bouquet.as_ref() {
              <div class="tp__source-editor__stack-layer">
                  <TargetBouquetView target_name={target_name.clone()} on_back={close_target_bouquet} />
              </div>
          }
        </div>
        </ContextProvider<SourceEditorContext>>
    }
}

fn update_connection(
    ox: f32,
    oy: f32,
    zoom_factor: f32,
    from_block: &Block,
    to_block: &Block,
) -> (String, (f32, f32, f32, f32)) {
    let from_x = (from_block.position.0 * zoom_factor) + (BLOCK_WIDTH * zoom_factor) + ox;
    let from_y = (from_block.position.1 * zoom_factor) + (BLOCK_MIDDLE_Y * zoom_factor) + oy;
    let to_x = (to_block.position.0 * zoom_factor) + ox;
    let to_y = (to_block.position.1 * zoom_factor) + (BLOCK_MIDDLE_Y * zoom_factor) + oy;
    let dx = to_x - from_x;
    let ctrl = dx * 0.5;
    (
        format!("M {} {} C {} {}, {} {}, {} {}", from_x, from_y, from_x + ctrl, from_y, to_x - ctrl, to_y, to_x, to_y),
        (from_x, from_y, to_x, to_y),
    )
}

fn hide_selection_rect(rect: &Element) -> Result<(), wasm_bindgen::JsValue> {
    rect.set_attribute("width", "0")?;
    rect.set_attribute("height", "0")
}

fn update_selection_rect(rect: &Element, x: f32, y: f32, w: f32, h: f32) -> Result<(), wasm_bindgen::JsValue> {
    rect.set_attribute("x", &x.to_string())?;
    rect.set_attribute("y", &y.to_string())?;
    rect.set_attribute("width", &w.to_string())?;
    rect.set_attribute("height", &h.to_string())
}

fn compute_normalized_selection_rect(selection_start: Position, mouse_x: f32, mouse_y: f32) -> (f32, f32, f32, f32) {
    // compute normalized rect
    let (start_x, start_y) = selection_start;
    let x = start_x.min(mouse_x);
    let y = start_y.min(mouse_y);
    let w = (mouse_x - start_x).abs();
    let h = (mouse_y - start_y).abs();
    (x, y, w, h)
}

fn compute_port_snap_distance(
    block_position: Position,
    mouse_x: f32,
    mouse_y: f32,
    canvas_ox: f32,
    canvas_oy: f32,
    zoom_factor: f32,
) -> Option<Position> {
    let port_x = (block_position.0 * zoom_factor) + canvas_ox;
    let port_y = (block_position.1 * zoom_factor) + (BLOCK_MIDDLE_Y * zoom_factor) + canvas_oy;
    let dx = mouse_x - port_x;
    let dy = mouse_y - port_y;
    let dist_sq = dx * dx + dy * dy;
    if dist_sq < PORT_SNAP_THRESHOLD {
        Some((port_x, port_y))
    } else {
        None
    }
}

fn update_pending_line(line: &Element, from: Position, to: Position) -> Result<(), wasm_bindgen::JsValue> {
    line.set_attribute("x1", &from.0.to_string())?;
    line.set_attribute("y1", &from.1.to_string())?;
    line.set_attribute("x2", &to.0.to_string())?;
    line.set_attribute("y2", &to.1.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer_sources() -> SourcesConfigDto {
        let mut sources: SourcesConfigDto = serde_json::from_value(serde_json::json!({
            "inputs": [
                {"name": "first", "type": "xtream", "url": "https://first.example"},
                {"name": "second", "type": "xtream", "url": "https://second.example"}
            ],
            "sources": [
                {"inputs": ["second", "first"], "targets": [
                    {"name": "bound", "mixer": "Sports", "output": [
                        {"type": "xtream"}, {"type": "m3u", "filename": "original.m3u"}
                    ]},
                    {"name": "plain", "output": [{"type": "m3u", "filename": "plain.m3u"}]}
                ], "mixers": [
                    {"name": "Sports", "live": [{"name": "Match", "candidates": [
                        {"input": "first", "stream_id": "100"}, {"input": "second", "stream_id": "200"}
                    ]}], "categories": [{"name": "Sports", "channels": ["Match"]}]},
                    {"name": "Unbound", "enabled": false}
                ]},
                {"inputs": ["second", "first"], "targets": [
                    {"name": "separate", "output": [{"type": "xtream"}]}
                ]}
            ]
        }))
        .unwrap();
        for (index, input) in sources.inputs.iter_mut().enumerate() {
            input.id = u16::try_from(index + 1).unwrap();
        }
        for (index, target) in sources.sources.iter_mut().flat_map(|source| &mut source.targets).enumerate() {
            target.id = u16::try_from(index + 1).unwrap();
        }
        sources
    }

    fn loaded_mixer_graph() -> EditorState {
        load_editor_graph(Rc::new(AppConfigDto { sources: mixer_sources(), ..Default::default() }))
    }

    #[test]
    fn mixer_checkout_rejects_an_ambiguous_unqualified_input_wire() {
        let sources: SourcesConfigDto = serde_json::from_value(serde_json::json!({
            "inputs": [
                {"name":"alpha", "id":1, "type":"xtream", "url":"https://alpha.example"},
                {"name":"beta", "id":2, "type":"xtream", "url":"https://beta.example"}
            ],
            "sources": [
                {"source_key":"alpha-source", "inputs":["alpha"], "targets":[]},
                {"source_key":"beta-source", "inputs":["beta"], "targets":[]}
            ]
        }))
        .unwrap();
        let select_beta = |sources| {
            let mut state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
            let id = state.next_id;
            state.blocks.push(create_block(id, BlockType::Mixer, create_instance(&BlockSpec::of(BlockType::Mixer))));
            state.connections.push(Connection { from: input_block_id(&state, "beta"), to: id });
            mixer_checkout_selection(&state, id).map(|selection| selection.initial_mixer.input_refs)
        };
        assert_eq!(select_beta(sources.clone()).unwrap()[0].source_key, "beta-source");
        let mut ambiguous = sources;
        ambiguous.sources[0].inputs.push("beta".into());
        assert!(select_beta(ambiguous).unwrap_err().contains("ambiguous"));
    }

    #[test]
    fn mixer_identity_resolves_saved_mixer_by_owner_source_key_and_name() {
        let mut sources = mixer_sources();
        sources.sources[0].source_key = "owner-key".to_owned();
        let (source_index, mixer) = mixer_owner_and_name(&sources, "owner-key:Sports").expect("saved Mixer");
        assert_eq!(source_index, 0);
        assert_eq!(mixer.name, "Sports");
        assert!(mixer_owner_and_name(&sources, "another-key:Sports").is_none());
    }

    fn xtream_input(name: &str) -> BlockInstance {
        BlockInstance::Input(Rc::new(ConfigInputDto {
            name: name.into(),
            input_type: InputType::Xtream,
            url: "http://127.0.0.1:1".into(),
            username: Some("fixture".into()),
            password: Some("fixture".into()),
            ..Default::default()
        }))
    }

    #[test]
    fn mixer_target_round_trips_as_one_target_between_its_inputs_and_outputs() {
        let mut state = load_editor_graph(Rc::new(AppConfigDto::default()));
        let (server_a, server_b, mixer, mix_output, tv, tv_output) = (1, 2, 3, 4, 5, 6);
        let blocks = [
            (server_a, BlockType::InputXtream, xtream_input("server-a")),
            (server_b, BlockType::InputXtream, xtream_input("server-b")),
            (mixer, BlockType::TargetMixer, create_instance(&BlockSpec::of(BlockType::TargetMixer))),
            (mix_output, BlockType::OutputXtream, create_instance(&BlockSpec::of(BlockType::OutputXtream))),
            (
                tv,
                BlockType::Target,
                BlockInstance::Target(Rc::new(ConfigTargetDto { name: "tv".into(), ..Default::default() })),
            ),
            (tv_output, BlockType::OutputXtream, create_instance(&BlockSpec::of(BlockType::OutputXtream))),
        ];
        for (id, block_type, instance) in blocks {
            state.blocks.push(create_block(id, block_type, instance));
        }
        state.next_id = tv_output + 1;
        let connections = [(server_a, mixer), (server_b, mixer), (mixer, mix_output), (server_b, tv), (tv, tv_output)];
        state.connections.extend(connections.map(|(from, to)| Connection { from, to }));

        let selection = mixer_target_selection(&state, mixer).expect("a Mixer Target opens checkout");
        assert!(selection.target_block.is_some() && !selection.is_existing);
        let server = |name: &str| std::sync::Arc::<str>::from(name);
        assert_eq!(selection.connected_inputs, [server("server-a"), server("server-b")]);
        let reviewed = MixerDto {
            name: "MIX".into(),
            live: vec![shared::model::MixerLiveChannelDto {
                name: "Esporte".into(),
                candidates: vec![
                    shared::model::MixerLiveCandidateDto { input: "server-b".into(), stream_id: "1".into() },
                    shared::model::MixerLiveCandidateDto { input: "server-a".into(), stream_id: "1".into() },
                ],
            }],
            ..selection.initial_mixer.clone()
        };
        let mut editor = state;
        let (saved, commit) =
            mixer_target_save(&mut editor, &selection, &reviewed).expect("the reviewed mix belongs to its Target");
        validate_canvas_sources(&saved, None).expect("Inputs -> Mixer Target -> Output is a valid canvas");
        assert!(editor.apply_block_form(commit.0, commit.1), "the canvas takes the mix once the save is accepted");
        assert_eq!(
            editor_state_to_sources_config(&editor).unwrap(),
            saved,
            "the accepted canvas equals the saved Sources"
        );
        let mix_source =
            saved.sources.iter().find(|source| source.targets.iter().any(|target| target.name == "MIX")).unwrap();
        assert_eq!(mix_source.inputs, [server("server-a"), server("server-b")], "the Inputs are the Target's own");
        assert!(mix_source.mixers.is_empty(), "nothing is stored between the Inputs and the Target");
        assert_eq!(mix_source.targets.len(), 1);
        let mix_target = &mix_source.targets[0];
        assert_eq!(mix_target.mix.as_ref().unwrap().live, reviewed.live, "save uses the reviewed origin priority");
        assert_eq!(mix_target.output.len(), 1);
        let tv_source =
            saved.sources.iter().find(|source| source.targets.iter().any(|target| target.name == "tv")).unwrap();
        assert!(tv_source.targets[0].mix.is_none(), "the ordinary Target is untouched");
        assert_eq!(tv_source.inputs, [server("server-b")]);
        assert_eq!(tv_source.targets[0].output.len(), 1);

        let reloaded = load_editor_graph(Rc::new(AppConfigDto {
            sources: serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap(),
            ..Default::default()
        }));
        let block = reloaded
            .blocks
            .iter()
            .find(|block| matches!(&block.instance, BlockInstance::Target(target) if target.name == "MIX"))
            .unwrap();
        assert_eq!(block.block_type, BlockType::TargetMixer);
        assert_eq!(reloaded.connections.len(), 5, "no block is added between Inputs and the Mixer Target");
        assert_eq!(editor_state_to_sources_config(&reloaded).unwrap(), saved);
    }

    #[test]
    fn saved_mixer_target_reopens_with_its_source_and_keeps_its_name() {
        let sources: SourcesConfigDto = serde_json::from_value(serde_json::json!({
            "inputs": [{"name":"one", "id":1, "type":"xtream", "url":"https://one.example"}],
            "sources": [{"source_key":"s", "inputs":["one"], "targets":[{
                "name": "Saved Mix",
                "mix": {"live": [{"name": "News", "candidates": [{"input": "one", "stream_id": "100"}]}]},
                "output": [{"type": "xtream"}]
            }]}]
        }))
        .unwrap();
        let state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let block_id = state
            .blocks
            .iter()
            .find(|block| block.block_type == BlockType::TargetMixer)
            .expect("Mixer Target block")
            .id;
        let selection = mixer_target_selection(&state, block_id).unwrap();
        assert!(selection.is_existing);
        assert_eq!(selection.source_index, Some(0));
        assert_eq!(selection.initial_mixer.name, "Saved Mix");
        assert_eq!(selection.initial_mixer.live[0].name, "News");
        assert_eq!(selection.initial_mixer.input_refs[0].source_key, "s");

        let mut editor = state;
        let (token, instance) = mixer_target_save(&mut editor, &selection, &MixerDto::default()).unwrap().1;
        assert!(editor.apply_block_form(token, instance.clone()));
        let BlockInstance::Target(target) = &instance else { panic!("Target") };
        assert_eq!(target.name, "Saved Mix", "a saved Target keeps its name; only its mix changes");
        assert_eq!(target.mix.as_ref().unwrap().live, [] as [shared::model::MixerLiveChannelDto; 0]);
    }

    #[test]
    fn rejected_mixer_target_save_leaves_no_edit_to_cancel() {
        let mut state = load_editor_graph(Rc::new(AppConfigDto::default()));
        state.blocks.push(create_block(1, BlockType::InputXtream, xtream_input("server-a")));
        state.blocks.push(create_block(
            2,
            BlockType::TargetMixer,
            create_instance(&BlockSpec::of(BlockType::TargetMixer)),
        ));
        state.next_id = 3;
        state.connections.push(Connection { from: 1, to: 2 });
        let selection = mixer_target_selection(&state, 2).unwrap();
        let reviewed = MixerDto {
            name: "MIX".into(),
            live: vec![shared::model::MixerLiveChannelDto {
                name: "Esporte".into(),
                candidates: vec![shared::model::MixerLiveCandidateDto {
                    input: "server-a".into(),
                    stream_id: "1".into(),
                }],
            }],
            ..selection.initial_mixer.clone()
        };

        let mut editor = state;
        let (saved, _) = mixer_target_save(&mut editor, &selection, &reviewed).unwrap();
        assert!(validate_canvas_sources(&saved, None).is_err(), "the reviewed canvas has no Output yet");
        let BlockInstance::Target(target) = &editor.get_block(2).unwrap().instance else { panic!("Target") };
        assert!(target.name.is_empty(), "a rejected save does not rename the Target on the canvas");
        assert!(target.mix.as_ref().unwrap().live.is_empty(), "a rejected save leaves no mix to persist or cancel");

        editor.replace_graph(load_editor_graph(Rc::new(AppConfigDto::default())));
        assert!(
            mixer_target_save(&mut editor, &selection, &reviewed).is_err(),
            "a checkout left open across a graph reload cannot write into a recycled block address"
        );
    }

    #[test]
    fn mixer_target_without_an_output_is_not_a_savable_target() {
        let mut state = load_editor_graph(Rc::new(AppConfigDto::default()));
        state.blocks.push(create_block(1, BlockType::InputXtream, xtream_input("server-a")));
        state.blocks.push(create_block(
            2,
            BlockType::TargetMixer,
            create_instance(&BlockSpec::of(BlockType::TargetMixer)),
        ));
        state.next_id = 3;
        state.connections.push(Connection { from: 1, to: 2 });
        let error = validate_canvas_sources(&editor_state_to_sources_config(&state).unwrap(), None)
            .expect_err("a Mixer Target publishes through at least one Output");
        assert!(error.contains("Missing output format"), "{error}");
    }

    #[test]
    fn mixer_saved_by_the_previous_format_is_kept_but_not_edited_or_copied() {
        let mut state = loaded_mixer_graph();
        let legacy = state.blocks.iter().find(|block| block.block_type.is_mixer()).expect("legacy Mixer").id;
        assert!(mixer_target_selection(&state, legacy).is_err(), "it is not a Mixer Target");
        state.selection.selected_blocks = HashSet::from([legacy]);
        assert!(!duplicate_selected_blocks(&mut state), "a copy could never be confirmed");
        assert_eq!(editor_state_to_sources_config(&state).unwrap().sources, mixer_sources().sources);
    }

    fn checkout_sources() -> SourcesConfigDto {
        serde_json::from_value(serde_json::json!({
            "inputs": [
                {"name":"one", "id":1, "type":"xtream", "url":"https://one.example"},
                {"name":"two", "id":2, "type":"xtream_batch", "url":"batch://two.txt"},
                {"name":"jelly", "id":3, "type":"jellyfin", "url":"https://jelly.example"}
            ],
            "sources": [
                {"source_key":"source-one", "inputs":["one"], "targets":[],
                 "mixers": [{"name":"Saved Mix", "live": [{"name":"Match", "candidates": [
                     {"input":"one", "stream_id":"100"}, {"input":"two", "stream_id":"200"},
                     {"input":"two", "stream_id":"201"}, {"input":"jelly", "stream_id":"300"},
                     {"input":"ghost", "stream_id":"400"}
                 ]}]}]},
                {"source_key":"source-two", "inputs":["two", "jelly"], "targets":[]}
            ]
        }))
        .unwrap()
    }

    fn checkout_inputs_of_saved_mixer(sources: SourcesConfigDto) -> Vec<String> {
        let config = Rc::new(AppConfigDto { sources, ..Default::default() });
        let state = load_editor_graph(Rc::clone(&config));
        let mixer = state.blocks.iter().find(|block| block.block_type.is_mixer()).expect("Mixer canvas block");
        let BlockInstance::Mixer { draft_id } = &mixer.instance else { panic!("Mixer canvas block") };
        let (_, saved) = mixer_owner_and_name(&config.sources, draft_id).expect("saved Mixer");
        mixer_checkout_inputs(&state, mixer.id, Some(saved)).iter().map(ToString::to_string).collect()
    }

    #[test]
    fn mixer_checkout_offers_registered_xtream_candidate_inputs_when_refs_are_empty() {
        let inputs = checkout_inputs_of_saved_mixer(checkout_sources());
        assert_eq!(
            inputs,
            ["one", "two"],
            "offer each eligible Input once, including Xtream Batch from another Source"
        );
    }

    #[test]
    fn reopened_mixer_without_refs_can_be_saved_without_dropping_foreign_candidates() {
        use crate::model::mixer_checkout::MixerCheckoutDraft;

        let mut sources = checkout_sources();
        let mixer = &mut sources.sources[0].mixers[0];
        mixer.live[0].candidates.retain(|candidate| ["one", "two"].contains(&candidate.input.as_ref()));
        let reviewed = mixer.clone();
        let inputs = checkout_inputs_of_saved_mixer(sources.clone());
        let mut draft =
            MixerCheckoutDraft::for_existing("0".into(), inputs.into_iter().map(std::sync::Arc::from), reviewed);
        draft.advance().expect("Channels should accept the saved foreign candidates");
        draft.advance().unwrap();
        draft.continue_without_probe().unwrap();

        let save = draft.prepare_save(&sources, 0, Some("r1"), Some("r1")).unwrap();
        assert_eq!(save.sources, sources, "reopening and saving does not change candidates or canvas wiring");
    }

    fn mixer_wired_inputs(state: &EditorState, mixer: BlockId) -> Vec<String> {
        state
            .connections
            .iter()
            .filter(|connection| connection.to == mixer)
            .filter_map(|connection| match state.get_block(connection.from).map(|block| &block.instance) {
                Some(BlockInstance::Input(input)) => Some(input.name.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn legacy_mixer_wires_connect_only_xtream_inputs_of_its_source() {
        let mut sources = checkout_sources();
        sources.sources[0].inputs.push("jelly".into());
        let state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let mixer = state.blocks.iter().find(|block| block.block_type.is_mixer()).expect("Mixer canvas block");

        assert_eq!(mixer_wired_inputs(&state, mixer.id), ["one"], "a media-server Input never feeds a Mixer");
    }

    #[test]
    fn mixer_checkout_offers_only_xtream_inputs() {
        let mut sources = checkout_sources();
        sources.sources[0].inputs.push("jelly".into());
        sources.sources[0].mixers[0].input_refs = vec![
            shared::model::MixerInputRefDto { source_key: "source-one".into(), input_name: "jelly".into() },
            shared::model::MixerInputRefDto { source_key: "source-one".into(), input_name: "one".into() },
        ];

        let inputs = checkout_inputs_of_saved_mixer(sources);
        assert_eq!(inputs, ["one"], "a media-server Input is not offered even when a saved wire names it");
    }

    #[test]
    fn duplicating_a_selection_never_copies_a_mixer_saved_by_the_previous_format() {
        let mut sources = checkout_sources();
        sources.sources[0].mixers[0].input_refs =
            vec![shared::model::MixerInputRefDto { source_key: "source-one".into(), input_name: "one".into() }];
        sources.sources[0].mixers[0].targets = vec!["Kept Target".into()];
        sources.sources[0].targets = vec![ConfigTargetDto { name: "Kept Target".into(), ..Default::default() }];
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let mixer_id = state.blocks.iter().find(|block| block.block_type.is_mixer()).expect("Mixer canvas block").id;
        let blocks_before = state.blocks.len();
        state.selection.selected_blocks = [mixer_id].into_iter().collect();

        // A copy could never be confirmed, because the previous format no longer opens checkout.
        assert!(!duplicate_selected_blocks(&mut state));
        assert_eq!(state.blocks.len(), blocks_before, "nothing is copied");
        assert!(
            state.blocks.iter().filter(|block| block.block_type.is_mixer()).all(|block| block.loaded_id.is_some()),
            "only the saved Mixer remains"
        );
        assert_eq!(mixer_wired_inputs(&state, mixer_id), ["one"], "the saved Mixer keeps its wires");
    }

    #[test]
    fn mixer_checkout_offers_only_wired_inputs_when_the_mixer_has_saved_wires() {
        let mut sources = checkout_sources();
        sources.sources[0].mixers[0].input_refs =
            vec![shared::model::MixerInputRefDto { source_key: "source-one".into(), input_name: "one".into() }];
        let inputs = checkout_inputs_of_saved_mixer(sources);
        assert_eq!(inputs, ["one"], "saved refs are authoritative even when the Mixer still has unwired candidates");
    }

    #[test]
    fn mixer_checkout_of_an_unsaved_mixer_offers_only_its_wires() {
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: checkout_sources(), ..Default::default() }));
        state.blocks.push(create_block(
            state.next_id,
            BlockType::Mixer,
            BlockInstance::Mixer { draft_id: "source-two:New Mixer".into() },
        ));
        let mixer = state.blocks.last().expect("new Mixer block").id;
        for name in ["two", "one"] {
            state.connections.push(Connection { from: input_block_id(&state, name), to: mixer });
        }
        let inputs: Vec<String> = mixer_checkout_inputs(&state, mixer, None).iter().map(ToString::to_string).collect();
        assert_eq!(inputs, ["two", "one"], "a Mixer without a saved definition offers its wires in canvas order");
    }

    #[test]
    fn mixer_save_preserves_input_wire_order_across_sources_without_changing_targets() {
        let mut sources: SourcesConfigDto = serde_json::from_value(serde_json::json!({
            "inputs": [
                {"name":"one", "id":1, "type":"xtream", "url":"https://one.example"},
                {"name":"two", "id":2, "type":"xtream", "url":"https://two.example"}
            ],
            "sources": [
                {"source_key":"source-one", "inputs":["one"], "targets":[{"name":"Target one", "output":[{"type":"xtream"}]}]},
                {"source_key":"source-two", "inputs":["two"], "targets":[{"name":"Target two", "output":[{"type":"m3u","filename":"two.m3u"}]}]}
            ]
        })).unwrap();
        for (index, source) in sources.sources.iter_mut().enumerate() {
            source.targets[0].id = u16::try_from(index + 1).unwrap();
        }
        let target_snapshot = sources.sources.iter().map(|source| source.targets.clone()).collect::<Vec<_>>();
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: sources.clone(), ..Default::default() }));
        let mixer_id = state.next_id;
        state.blocks.push(create_block(mixer_id, BlockType::Mixer, create_instance(&BlockSpec::of(BlockType::Mixer))));
        for name in ["two", "one"] {
            state.connections.push(Connection { from: input_block_id(&state, name), to: mixer_id });
        }

        let selection = mixer_checkout_selection(&state, mixer_id).unwrap();
        let reviewed = MixerDto { name: "New Mix".into(), ..selection.initial_mixer };
        let saved =
            canvas_save_with_mixer(&state, &selection.draft_id, &reviewed).expect("Mixer edge save should succeed");
        assert_eq!(saved.sources[0].source_key, "source-one");
        assert_eq!(saved.sources[1].source_key, "source-two");
        let reloaded = load_editor_graph(Rc::new(AppConfigDto { sources: saved.clone(), ..Default::default() }));
        let reloaded_mixer =
            reloaded.blocks.iter().find(|block| block.block_type.is_mixer()).expect("saved Mixer reloads");
        assert_eq!(mixer_wired_inputs(&reloaded, reloaded_mixer.id), ["two", "one"]);
        let mixer = saved
            .sources
            .iter()
            .flat_map(|source| &source.mixers)
            .find(|mixer| mixer.name == "New Mix")
            .expect("Mixer should be persisted");
        assert_eq!(
            mixer.input_refs,
            vec![
                shared::model::MixerInputRefDto { source_key: "source-two".into(), input_name: "two".into() },
                shared::model::MixerInputRefDto { source_key: "source-one".into(), input_name: "one".into() },
            ]
        );
        let targets = saved
            .sources
            .iter()
            .filter(|source| !source.targets.is_empty())
            .map(|source| source.targets.clone())
            .collect::<Vec<_>>();
        assert_eq!(targets, target_snapshot);

        let mixer_id = reloaded_mixer.id;
        let mut reordered = reloaded;
        let edge = Connection { from: input_block_id(&reordered, "two"), to: mixer_id };
        reordered.connections.retain(|connection| connection != &edge);
        reordered.connections.push(edge);
        let resaved = editor_state_to_sources_config(&reordered).expect("Mixer priority reorder should save");
        let references = &resaved
            .sources
            .iter()
            .flat_map(|source| &source.mixers)
            .find(|mixer| mixer.name == "New Mix")
            .unwrap()
            .input_refs;
        assert_eq!(references.iter().map(|input| input.input_name.as_ref()).collect::<Vec<_>>(), ["one", "two"]);
    }

    #[test]
    fn mixer_loader_does_not_rebind_a_stale_source_key_by_matching_input_name() {
        let mut sources = mixer_sources();
        sources.sources[0].source_key = "owner-source".to_owned();
        sources.sources[0].mixers[0].input_refs = vec![shared::model::MixerInputRefDto {
            source_key: "deleted-source".to_owned(),
            input_name: "first".into(),
        }];
        let state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let mixer = state.blocks.iter().find(|block| block.block_type.is_mixer()).expect("Mixer canvas block");
        assert_eq!(
            state.connections.iter().filter(|edge| edge.to == mixer.id).count(),
            0,
            "a matching Input name in another Source must not take over a stale endpoint"
        );
    }

    #[test]
    fn loaded_mixer_is_a_canvas_block_with_input_wires_and_no_synthetic_output() {
        let state = loaded_mixer_graph();
        let mixer = state.blocks.iter().find(|block| block.block_type.is_mixer()).expect("Mixer canvas block");
        let incoming = state.connections.iter().filter(|edge| edge.to == mixer.id).count();
        let outgoing = state.connections.iter().filter(|edge| edge.from == mixer.id).count();
        assert_eq!(incoming, 2, "Mixer should connect to both configured inputs");
        assert_eq!(outgoing, 0, "an empty Mixer must not fabricate an Xtream Output block");
        assert!(state
            .blocks
            .iter()
            .any(|block| matches!(&block.instance, BlockInstance::Target(target) if target.name == "bound")));
        assert!(
            state.connections.iter().any(|edge| {
                matches!(state.get_block(edge.from).map(|block| block.block_type), Some(BlockType::InputXtream))
                    && state.get_block(edge.to).is_some_and(|block| block.block_type.is_target())
            }),
            "the existing Input → Target publication edge remains"
        );
    }

    #[test]
    fn saved_mixer_hydrates_only_target_wires_without_changing_publication() {
        let mut sources = mixer_sources();
        sources.sources[0].source_key = "source-one".into();
        sources.sources[1].source_key = "source-two".into();
        let owned_output =
            TargetOutputDto::M3u(M3uTargetOutputDto { filename: Some("mixer-owned.m3u".into()), ..Default::default() });
        sources.sources[0].mixers[0].targets = vec!["plain".into(), "separate".into()];
        sources.sources[0].mixers[0].outputs = vec![owned_output.clone()];
        let target_snapshot = sources.sources.iter().map(|source| source.targets.clone()).collect::<Vec<_>>();

        let state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let mixer = state
            .blocks
            .iter()
            .find(
                |block| matches!(&block.instance, BlockInstance::Mixer { draft_id } if draft_id == "source-one:Sports"),
            )
            .expect("saved Mixer block")
            .id;
        let outgoing = state
            .connections
            .iter()
            .filter(|edge| edge.from == mixer)
            .map(|edge| state.get_block(edge.to).expect("Mixer edge endpoint"))
            .collect::<Vec<_>>();

        assert!(outgoing
            .iter()
            .any(|block| matches!(&block.instance, BlockInstance::Target(target) if target.name == "plain")));
        assert!(outgoing
            .iter()
            .any(|block| matches!(&block.instance, BlockInstance::Target(target) if target.name == "separate")));
        assert_eq!(outgoing.len(), 2, "a Mixer can only feed the configured Targets");
        assert!(
            !state.blocks.iter().any(|block| {
                matches!(&block.instance, BlockInstance::Output(output) if output.as_ref() == &owned_output)
            }),
            "old direct Mixer output settings must not create an Output block"
        );
        assert_eq!(
            state
                .blocks
                .iter()
                .filter_map(|block| match &block.instance {
                    BlockInstance::Target(target) => Some(target.as_ref().clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            target_snapshot.into_iter().flatten().collect::<Vec<_>>(),
            "Mixer hydration must not change Target DTOs"
        );
        let saved = editor_state_to_sources_config(&state).expect("existing experimental settings must not block save");
        assert_eq!(saved.sources[0].mixers[0].targets, ["plain", "separate"]);
        assert_eq!(saved.sources[0].mixers[0].outputs.as_slice(), std::slice::from_ref(&owned_output));
    }

    #[test]
    fn mixer_target_edges_persist_and_reload_without_changing_targets() {
        let mut sources = mixer_sources();
        sources.sources[0].source_key = "source-one".into();
        sources.sources[1].source_key = "source-two".into();
        let target_snapshot = sources.sources.iter().map(|source| source.targets.clone()).collect::<Vec<_>>();
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let mixer = state
            .blocks
            .iter()
            .find(
                |block| matches!(&block.instance, BlockInstance::Mixer { draft_id } if draft_id == "source-one:Sports"),
            )
            .expect("saved Mixer block")
            .id;
        state.connections.push(Connection { from: mixer, to: target_block_id(&state, "plain") });

        let saved = editor_state_to_sources_config(&state).expect("Mixer egress save should succeed");
        let saved_mixer = saved.sources[0].mixers.iter().find(|mixer| mixer.name == "Sports").expect("saved Mixer");
        assert_eq!(saved_mixer.targets, ["plain"]);
        assert_eq!(saved.sources.iter().map(|source| source.targets.clone()).collect::<Vec<_>>(), target_snapshot);

        let reloaded = load_editor_graph(Rc::new(AppConfigDto { sources: saved, ..Default::default() }));
        let reloaded_mixer = reloaded
            .blocks
            .iter()
            .find(
                |block| matches!(&block.instance, BlockInstance::Mixer { draft_id } if draft_id == "source-one:Sports"),
            )
            .expect("saved Mixer block")
            .id;
        assert!(reloaded
            .connections
            .contains(&Connection { from: reloaded_mixer, to: target_block_id(&reloaded, "plain") }));
    }

    #[test]
    fn canvas_save_rejects_a_direct_mixer_to_output_edge() {
        let mut state = loaded_mixer_graph();
        let mixer = state.blocks.iter().find(|block| block.block_type.is_mixer()).expect("saved Mixer").id;
        let output_id = state.next_id;
        state.blocks.push(create_block(
            output_id,
            BlockType::OutputM3u,
            BlockInstance::Output(Rc::new(TargetOutputDto::M3u(M3uTargetOutputDto::default()))),
        ));
        state.next_id += 1;
        state.connections.push(Connection { from: mixer, to: output_id });

        let error = editor_state_to_sources_config(&state).expect_err("an Output requires a Target upstream");
        assert!(error.contains("only feed Target blocks"), "{error}");
    }

    #[test]
    fn mixer_egress_save_keeps_qualified_ingress_when_input_names_are_shared() {
        let mut sources = mixer_sources();
        sources.sources[0].source_key = "source-one".into();
        sources.sources[1].source_key = "source-two".into();
        // Both Sources list "first"; the saved ingress names the one that owns it.
        let qualified = shared::model::MixerInputRefDto { source_key: "source-two".into(), input_name: "first".into() };
        sources.sources[0].mixers[0].input_refs = vec![qualified.clone()];
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let mixer = state
            .blocks
            .iter()
            .find(
                |block| matches!(&block.instance, BlockInstance::Mixer { draft_id } if draft_id == "source-one:Sports"),
            )
            .expect("saved Mixer block")
            .id;
        state.connections.push(Connection { from: mixer, to: target_block_id(&state, "separate") });

        let saved =
            editor_state_to_sources_config(&state).expect("an egress-only edit must save with shared Input names");
        let saved_mixer = &saved.sources[0].mixers[0];
        assert_eq!(saved_mixer.targets, ["separate"]);
        // The ingress was not edited, so its qualified reference is kept as saved.
        assert_eq!(saved_mixer.input_refs, [qualified]);
    }

    #[test]
    fn mixer_egress_is_saved_into_the_source_that_holds_the_mixer() {
        // Sources built in memory may share an empty key, so the key prefix of a Mixer
        // identity does not name its owner; the saved definition does.
        let sources: SourcesConfigDto = serde_json::from_value(serde_json::json!({
            "inputs": [
                {"name": "one", "id": 1, "type": "xtream", "url": "https://one.example"},
                {"name": "two", "id": 2, "type": "xtream", "url": "https://two.example"}
            ],
            "sources": [
                {"inputs": ["one"], "targets": [{"name": "Target one", "output": [{"type": "xtream"}]}],
                 "mixers": [{"name": "Legacy mix"}]},
                {"inputs": ["two"], "targets": [{"name": "Target two", "output": [{"type": "m3u", "filename": "two.m3u"}]}],
                 "mixers": [{"name": "Other mix"}]}
            ]
        }))
        .unwrap();
        let target_names = |sources: &SourcesConfigDto| {
            sources.sources.iter().map(|source| source.targets.clone()).collect::<Vec<_>>()
        };
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: sources.clone(), ..Default::default() }));
        let mixer = state
            .blocks
            .iter()
            .find(|block| matches!(&block.instance, BlockInstance::Mixer { draft_id } if draft_id == ":Other mix"))
            .expect("saved Mixer block")
            .id;
        state.connections.push(Connection { from: mixer, to: target_block_id(&state, "Target one") });

        let saved = editor_state_to_sources_config(&state).expect("an egress edit of a saved Mixer must save");
        let mixer_names =
            |index: usize| saved.sources[index].mixers.iter().map(|mixer| mixer.name.as_str()).collect::<Vec<_>>();
        assert_eq!(mixer_names(0), ["Legacy mix"], "the Mixer must not be copied into another Source");
        assert_eq!(saved.sources[0].mixers[0].targets, Vec::<String>::new());
        assert_eq!(mixer_names(1), ["Other mix"]);
        assert_eq!(saved.sources[1].mixers[0].targets, ["Target one"]);
        assert!(saved.sources[1].mixers[0].input_refs.is_empty(), "an untouched legacy ingress stays implicit");
        assert_eq!(target_names(&saved), target_names(&sources), "Targets are not changed by Mixer egress");
    }

    fn target_block_id(state: &EditorState, name: &str) -> BlockId {
        state
            .blocks
            .iter()
            .find(|block| matches!(&block.instance, BlockInstance::Target(target) if target.name == name))
            .unwrap()
            .id
    }

    fn input_block_id(state: &EditorState, name: &str) -> BlockId {
        state
            .blocks
            .iter()
            .find(|block| matches!(&block.instance, BlockInstance::Input(input) if input.name.as_ref() == name))
            .unwrap()
            .id
    }

    #[test]
    fn source_editor_rejects_stale_output_form_after_graph_refresh() {
        let mut state = loaded_mixer_graph();
        let output = state.connections.iter().find(|conn| conn.from == target_block_id(&state, "bound")).unwrap().to;
        let old_form = state.form_token(output);
        let mut refreshed = mixer_sources();
        refreshed.sources[0].targets[0].name = "new-target".into();
        let graph = load_editor_graph(Rc::new(AppConfigDto { sources: refreshed, ..Default::default() }));
        state.replace_graph(graph);
        assert!(state
            .connections
            .iter()
            .any(|conn| conn.from == target_block_id(&state, "new-target") && conn.to == output));

        let changed = create_instance(&BlockSpec::of(BlockType::OutputXtream));
        assert!(!state.apply_block_form(old_form, changed.clone()));
        assert!(state.apply_block_form(state.form_token(output), changed), "a freshly opened form is still editable");
    }

    #[test]
    fn source_editor_rejects_stale_output_form_after_block_reindex() {
        let mut state = loaded_mixer_graph();
        let bound = target_block_id(&state, "bound");
        let plain = target_block_id(&state, "plain");
        let output = state
            .connections
            .iter()
            .find(|conn| conn.from == bound && state.get_block(conn.to).unwrap().block_type == BlockType::OutputM3u)
            .unwrap()
            .to;
        let old_form = state.form_token(output);
        let other_output = state.connections.iter().find(|conn| conn.from == plain).unwrap().to;
        assert!(state.remove_block(bound));
        assert!(state.remove_block(bound)); // The old bound Xtream output shifts into the deleted Target slot.
        assert!(state.connections.iter().any(|conn| conn.from == plain - 2 && conn.to == other_output - 2));
        assert_eq!(output, other_output - 2, "the other Target's M3U occupies the old form address");

        assert!(!state.apply_block_form(old_form, create_instance(&BlockSpec::of(BlockType::OutputM3u))));
    }

    #[test]
    fn source_editor_second_save_keeps_accepted_provider_when_override_block_is_deleted() {
        let mut base = mixer_sources();
        let old: shared::model::ConfigProviderDto = serde_json::from_value(serde_json::json!({
            "name": "upstream", "urls": ["https://old.example"]
        }))
        .unwrap();
        let updated: shared::model::ConfigProviderDto = serde_json::from_value(serde_json::json!({
            "name": "upstream", "urls": ["https://updated.example"]
        }))
        .unwrap();
        base.provider = Some(vec![old]);
        base.inputs.push(ConfigInputDto {
            id: 3,
            name: "unused".into(),
            provider: Some(vec![updated.clone()]),
            ..Default::default()
        });
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: base, ..Default::default() }));
        let sent = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(sent.provider.as_deref(), Some(std::slice::from_ref(&updated)));
        assert!(state.remove_block(input_block_id(&state, "unused")));
        assert_eq!(
            editor_state_to_sources_config(&state).unwrap().provider.unwrap()[0].urls[0].as_ref(),
            "https://old.example"
        );

        // The first POST completed after the local edit. The next payload uses its accepted providers.
        state.accept_saved_sources(None, Some("accepted".into()), sent.provider);
        assert_eq!(state.source_revision.as_deref(), Some("accepted"));
        let next = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(next.provider.as_deref(), Some(std::slice::from_ref(&updated)));
    }

    #[test]
    fn source_editor_second_save_keeps_newer_provider_override_after_first_accept() {
        let mut state = loaded_mixer_graph();
        let original: shared::model::ConfigProviderDto = serde_json::from_value(serde_json::json!({
            "name": "upstream", "urls": ["https://first-save.example"]
        }))
        .unwrap();
        let newer: shared::model::ConfigProviderDto = serde_json::from_value(serde_json::json!({
            "name": "upstream", "urls": ["https://newer-edit.example"]
        }))
        .unwrap();
        let input = input_block_id(&state, "first");
        let set_provider = |state: &mut EditorState, provider| {
            let BlockInstance::Input(dto) = &mut state.get_block_mut(input).unwrap().instance else { panic!("input") };
            Rc::make_mut(dto).provider = Some(vec![provider]);
        };
        set_provider(&mut state, original);
        let sent = editor_state_to_sources_config(&state).unwrap();
        set_provider(&mut state, newer.clone());
        state.accept_saved_sources(None, Some("accepted".into()), sent.provider);
        assert_eq!(editor_state_to_sources_config(&state).unwrap().provider, Some(vec![newer]));
    }

    #[test]
    fn source_editor_second_save_prefers_newer_refreshed_provider_snapshot_over_late_ack() {
        let mut state = loaded_mixer_graph();
        state.source_revision = Some("old".into());
        let mut base = mixer_sources();
        let refreshed_provider: ConfigProviderDto = serde_json::from_value(serde_json::json!({
            "name": "upstream", "urls": ["https://from-refresh.example"]
        }))
        .unwrap();
        base.provider = Some(vec![refreshed_provider.clone()]);
        let mut refreshed = load_editor_graph(Rc::new(AppConfigDto { sources: base, ..Default::default() }));
        refreshed.source_revision = Some("refreshed".into());
        state.replace_graph(refreshed);

        assert!(!state.accept_saved_sources(Some("old"), Some("late-ack".into()), None));
        assert_eq!(state.source_revision.as_deref(), Some("refreshed"));
        assert_eq!(editor_state_to_sources_config(&state).unwrap().provider, Some(vec![refreshed_provider]));
    }

    #[test]
    fn source_editor_preserves_initially_targetless_mixer_sources_in_order() {
        let mut base = mixer_sources();
        let empty = |name: &str| ConfigSourceDto {
            source_key: String::new(),
            inputs: vec!["second".into(), "first".into()],
            targets: Vec::new(),
            mixers: vec![shared::model::MixerDto { name: name.into(), ..Default::default() }],
        };
        base.sources.insert(0, empty("first empty"));
        base.sources.insert(2, empty("middle empty"));
        base.sources.push(empty("last empty"));
        base.sources.push(empty("another last empty"));
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: base.clone(), ..Default::default() }));
        let id = state.next_id;
        let target = ConfigTargetDto { name: "new target".into(), ..Default::default() };
        state.blocks.push(create_block(id, BlockType::Target, BlockInstance::Target(Rc::new(target.clone()))));
        state.connections.push(Connection { from: input_block_id(&state, "first"), to: id });

        let saved = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(&saved.sources[..base.sources.len()], base.sources.as_slice());
        assert_eq!(saved.sources[base.sources.len()].targets, [target]);
    }

    #[test]
    fn source_editor_mixer_never_enters_the_target_canvas() {
        let base = mixer_sources();
        let graph = load_editor_graph(Rc::new(AppConfigDto { sources: base.clone(), ..Default::default() }));
        for (name, expected_inputs, expected_outputs) in [("bound", 2, 2), ("plain", 2, 1), ("separate", 2, 1)] {
            let target = target_block_id(&graph, name);
            let incoming = graph.connections.iter().filter(|edge| edge.to == target).collect::<Vec<_>>();
            assert_eq!(incoming.len(), expected_inputs, "{name} retains all direct Source input connections");
            for edge in incoming {
                assert!(graph.get_block(edge.from).unwrap().block_type.is_input(), "non-input wired to {name}");
            }
            let outgoing = graph.connections.iter().filter(|edge| edge.from == target).collect::<Vec<_>>();
            assert_eq!(outgoing.len(), expected_outputs, "{name} retains its output connections");
            for edge in outgoing {
                assert!(graph.get_block(edge.to).unwrap().block_type.is_output(), "non-output wired to {name}");
            }
        }
        assert_eq!(editor_state_to_sources_config(&graph).unwrap().sources, base.sources);
    }

    #[test]
    fn source_editor_rejects_split_mixer_source() {
        let mut state = loaded_mixer_graph();
        let plain = target_block_id(&state, "plain");
        let first = input_block_id(&state, "first");
        state.connections.retain(|conn| (conn.from, conn.to) != (first, plain));
        assert!(editor_state_to_sources_config(&state).is_err());

        state.connections.push(Connection { from: first, to: plain });
        let repaired = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(repaired.sources, mixer_sources().sources);
    }

    #[test]
    fn source_editor_rejects_renamed_candidate_even_when_name_is_reused() {
        let mut state = loaded_mixer_graph();
        let first = input_block_id(&state, "first");
        state.selection.selected_blocks = HashSet::from([first]);
        assert!(duplicate_selected_blocks(&mut state));
        let copy = input_block_id(&state, "first_copy");
        for (id, name) in [(first, "renamed"), (copy, "first")] {
            let BlockInstance::Input(input) = &mut state.get_block_mut(id).unwrap().instance else {
                panic!("expected an input")
            };
            Rc::make_mut(input).name = name.into();
        }
        // Rewire both original Targets to the clone so their input names and DTO IDs still match.
        for conn in &mut state.connections {
            if conn.from == first {
                conn.from = copy;
            }
        }
        assert!(editor_state_to_sources_config(&state).is_err());
    }

    #[test]
    fn source_editor_rejects_replacing_deleted_candidate_with_same_name_and_dto_id() {
        let mut state = loaded_mixer_graph();
        let first = input_block_id(&state, "first");
        let replacement = state.get_block(first).unwrap().instance.clone();
        assert!(state.remove_block(first));
        let new_id = state.next_id;
        state.blocks.push(create_block(new_id, BlockType::InputXtream, replacement));
        for name in ["bound", "plain", "separate"] {
            state.connections.push(Connection { from: new_id, to: target_block_id(&state, name) });
        }
        assert!(editor_state_to_sources_config(&state).is_err());
    }

    #[test]
    fn source_editor_refuses_to_save_after_a_saved_mixer_is_deleted() {
        let mut state = loaded_mixer_graph();
        let saved_id = state
            .blocks
            .iter()
            .find(|block| matches!(&block.instance, BlockInstance::Mixer { draft_id } if draft_id == ":Sports"))
            .expect("saved Mixer")
            .id;
        assert!(state.remove_block(saved_id));
        assert!(
            matches!(
                &state.get_block(saved_id).unwrap().instance,
                BlockInstance::Mixer { draft_id } if draft_id == ":Unbound"
            ),
            "a different Mixer takes the deleted block's canvas address"
        );

        let error = editor_state_to_sources_config(&state).expect_err("a missing saved Mixer blocks the save");
        assert!(error.contains("Mixer 'Sports'") && error.contains("restore"), "{error}");
    }

    #[test]
    fn new_mixer_is_saved_and_reopened_without_any_wires_or_prior_sources() {
        let mut state = load_editor_graph(Rc::new(AppConfigDto::default()));
        let mixer = state.next_id;
        state.blocks.push(create_block(mixer, BlockType::Mixer, create_instance(&BlockSpec::of(BlockType::Mixer))));
        let selection = mixer_checkout_selection(&state, mixer).expect("open an empty Mixer");
        assert_eq!(selection.connected_inputs, [] as [std::sync::Arc<str>; 0]);
        assert!(state.loaded_config.as_ref().unwrap().sources.sources.is_empty(), "opening does not create a Source");
        let reviewed = MixerDto { name: "Mix in progress".into(), ..selection.initial_mixer };
        let payload = canvas_save_with_mixer(&state, &selection.draft_id, &reviewed).unwrap();
        validate_canvas_sources(&payload, None).unwrap();
        assert_eq!(payload.inputs, [] as [shared::model::ConfigInputDto; 0]);
        let [source] = payload.sources.as_slice() else { panic!("one Mixer-only Source") };
        assert_ne!(source.source_key, "");
        assert!(source.inputs.is_empty() && source.targets.is_empty());
        let reloaded = load_editor_graph(Rc::new(AppConfigDto { sources: payload.clone(), ..Default::default() }));
        assert_eq!(reloaded.connections, [] as [Connection; 0]);
        assert_eq!(editor_state_to_sources_config(&reloaded).unwrap(), payload);
    }

    #[test]
    fn new_mixer_only_path_round_trips_with_a_new_input_and_target_output() {
        let mut state = load_editor_graph(Rc::new(AppConfigDto::default()));
        let input = state.next_id;
        let (mixer, target, output) = (input + 1, input + 2, input + 3);
        state.blocks.extend([
            create_block(
                input,
                BlockType::InputXtream,
                BlockInstance::Input(Rc::new(ConfigInputDto {
                    name: "server-a".into(),
                    input_type: InputType::Xtream,
                    url: "http://127.0.0.1:1".into(),
                    username: Some("fixture".into()),
                    password: Some("fixture".into()),
                    ..Default::default()
                })),
            ),
            create_block(mixer, BlockType::Mixer, create_instance(&BlockSpec::of(BlockType::Mixer))),
            create_block(
                target,
                BlockType::Target,
                BlockInstance::Target(Rc::new(ConfigTargetDto { name: "TV".into(), ..Default::default() })),
            ),
            create_block(output, BlockType::OutputXtream, create_instance(&BlockSpec::of(BlockType::OutputXtream))),
        ]);
        state.next_id = output + 1;
        state.connections.extend([
            Connection { from: input, to: mixer },
            Connection { from: mixer, to: target },
            Connection { from: target, to: output },
        ]);
        let selection = mixer_checkout_selection(&state, mixer).expect("new Inputs do not need a saved Source first");
        assert_eq!(selection.connected_inputs, [std::sync::Arc::<str>::from("server-a")]);
        let reviewed = MixerDto { name: "Mix".into(), ..selection.initial_mixer };
        let payload = canvas_save_with_mixer(&state, &selection.draft_id, &reviewed).unwrap();
        validate_canvas_sources(&payload, None).expect("the save path must accept the Mixer-only route");
        let reloaded = load_editor_graph(Rc::new(AppConfigDto {
            sources: serde_json::from_value(serde_json::to_value(&payload).unwrap()).unwrap(),
            ..Default::default()
        }));
        let tv = target_block_id(&reloaded, "TV");
        let node = reloaded.blocks.iter().find(|block| block.block_type.is_mixer()).unwrap();
        assert_eq!(mixer_wired_inputs(&reloaded, node.id), ["server-a"]);
        assert_eq!(
            reloaded.connections.iter().filter(|edge| edge.to == tv).collect::<Vec<_>>(),
            [&Connection { from: node.id, to: tv }]
        );
        assert_eq!(reloaded.connections.len(), 3);

        state.connections.retain(|edge| edge.to != output);
        let incomplete = canvas_save_with_mixer(&state, &selection.draft_id, &reviewed).unwrap();
        let error = validate_canvas_sources(&incomplete, None).expect_err("a Target still needs its own Output");
        assert!(error.contains("Missing output format for TV"), "{error}");
    }

    #[test]
    fn mixer_only_target_regrouping_keeps_the_saved_input_source_key() {
        let mut sources = checkout_sources();
        sources.sources[0].mixers.clear();
        sources.sources[0].targets = vec![ConfigTargetDto {
            id: 1,
            name: "TV".into(),
            output: vec![TargetOutputDto::Xtream(Default::default())],
            ..Default::default()
        }];
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let target = target_block_id(&state, "TV");
        let input = input_block_id(&state, "one");
        let mixer = state.next_id;
        state.blocks.push(create_block(mixer, BlockType::Mixer, create_instance(&BlockSpec::of(BlockType::Mixer))));
        state.connections.retain(|edge| edge.from != input || edge.to != target);
        state.connections.extend([Connection { from: input, to: mixer }, Connection { from: mixer, to: target }]);
        let selection = mixer_checkout_selection(&state, mixer).unwrap();
        let reviewed = MixerDto { name: "TV Mix".into(), ..selection.initial_mixer };
        let saved = canvas_save_with_mixer(&state, &selection.draft_id, &reviewed).unwrap();
        let definition = saved.sources.iter().flat_map(|source| &source.mixers).next().unwrap();
        let record =
            saved.sources.iter().find(|source| source.source_key == definition.input_refs[0].source_key).unwrap();
        assert_eq!(record.source_key, "source-one");
        assert_eq!(record.targets, [] as [shared::model::ConfigTargetDto; 0]);
        assert_eq!(record.inputs, [std::sync::Arc::<str>::from("one")]);
        assert_eq!(definition.targets, ["TV"]);
        let reloaded = load_editor_graph(Rc::new(AppConfigDto { sources: saved.clone(), ..Default::default() }));
        assert_eq!(editor_state_to_sources_config(&reloaded).unwrap(), saved);
    }

    #[test]
    fn saved_canvas_mixer_can_lose_its_final_wire_without_inheriting_inputs() {
        let mut base = mixer_sources();
        base.sources[0].source_key = "base".into();
        base.sources[1].source_key = "other".into();
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: base, ..Default::default() }));
        let mixer = state.blocks.iter().find(|block| block.block_type.is_mixer()).unwrap().id;
        assert_ne!(mixer_wired_inputs(&state, mixer), [] as [std::string::String; 0]);
        state.connections.retain(|edge| edge.to != mixer);
        let saved = editor_state_to_sources_config(&state).unwrap();
        assert!(saved.sources[0].mixers[0].has_explicit_input_wiring());
        assert_eq!(saved.sources[0].mixers[0].input_refs, [] as [shared::model::MixerInputRefDto; 0]);
        let reloaded = load_editor_graph(Rc::new(AppConfigDto { sources: saved, ..Default::default() }));
        let mixer = reloaded.blocks.iter().find(|block| block.block_type.is_mixer()).unwrap().id;
        assert_eq!(mixer_wired_inputs(&reloaded, mixer), [] as [std::string::String; 0]);
        assert_eq!(
            mixer_checkout_selection(&reloaded, mixer).unwrap().connected_inputs,
            [] as [std::sync::Arc<str>; 0]
        );
    }

    #[test]
    fn ordinary_target_can_switch_from_direct_inputs_to_its_saved_mixer() {
        let mut base = mixer_sources();
        base.sources[0].source_key = "base".into();
        base.sources[1].source_key = "other".into();
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: base, ..Default::default() }));
        let plain = target_block_id(&state, "plain");
        let mixer = state.blocks.iter().find(|block| block.block_type.is_mixer()).unwrap().id;
        state.connections.retain(|edge| edge.to != plain);
        state.connections.push(Connection { from: mixer, to: plain });
        let saved = editor_state_to_sources_config(&state).unwrap();
        let original = &saved.sources[0];
        assert_eq!(original.targets[0].name, "bound");
        assert_eq!(original.targets[0].mixer.as_deref(), Some("Sports"));
        assert_eq!(original.mixers[0].targets, ["plain"]);
        let mixed =
            saved.sources.iter().find(|source| source.targets.iter().any(|target| target.name == "plain")).unwrap();
        assert_eq!(mixed.inputs, [] as [std::sync::Arc<str>; 0]);
        assert_eq!(mixed.targets[0].id, 2);
    }

    #[test]
    fn new_mixer_checkout_saves_wires_and_pending_target_edit_together() {
        let mut sources = checkout_sources();
        sources.sources[0].mixers.clear();
        sources.sources[0].targets =
            vec![ConfigTargetDto { id: 1, name: "Original Target".into(), ..Default::default() }];
        sources.sources[1].targets = vec![ConfigTargetDto { id: 2, name: "Other Target".into(), ..Default::default() }];
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: sources.clone(), ..Default::default() }));
        let mixer = state.next_id;
        state.blocks.push(create_block(mixer, BlockType::Mixer, create_instance(&BlockSpec::of(BlockType::Mixer))));
        let target = target_block_id(&state, "Original Target");
        for name in ["one", "two"] {
            state.connections.push(Connection { from: input_block_id(&state, name), to: mixer });
        }
        state.connections.push(Connection { from: mixer, to: target });
        let BlockInstance::Target(dto) = &mut state.get_block_mut(target).unwrap().instance else { panic!("Target") };
        Rc::make_mut(dto).name = "Edited Target".into();

        let selection =
            mixer_checkout_selection(&state, mixer).expect("pending canvas wires are available in checkout");
        assert_eq!(selection.connected_inputs.iter().map(AsRef::as_ref).collect::<Vec<_>>(), ["one", "two"]);
        assert!(!selection.is_existing, "an unreviewed draft is not a saved Mixer");
        let mut reviewed = selection.initial_mixer.clone();
        reviewed.name = "Reviewed Mixer".into();
        reviewed.live.push(shared::model::MixerLiveChannelDto {
            name: "Match".into(),
            candidates: vec![shared::model::MixerLiveCandidateDto { input: "two".into(), stream_id: "200".into() }],
        });

        let saved = canvas_save_with_mixer(&state, &selection.draft_id, &reviewed).expect("save the entire canvas");
        let entries: Vec<_> = saved.sources.iter().flat_map(|source| &source.mixers).collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Reviewed Mixer");
        assert_eq!(entries[0].live, reviewed.live);
        assert_eq!(entries[0].input_refs, selection.initial_mixer.input_refs);
        assert_eq!(entries[0].targets, ["Edited Target"]);
        assert_eq!(saved.sources[0].inputs, sources.sources[0].inputs);
        assert_eq!(saved.sources[0].targets[0].id, sources.sources[0].targets[0].id);
        assert_eq!(saved.sources[1].targets, sources.sources[1].targets);
        let reloaded = load_editor_graph(Rc::new(AppConfigDto { sources: saved, ..Default::default() }));
        let mixer = reloaded.blocks.iter().find(|block| block.block_type.is_mixer()).unwrap().id;
        assert_eq!(mixer_wired_inputs(&reloaded, mixer), ["one", "two"]);
        assert!(reloaded
            .connections
            .contains(&Connection { from: mixer, to: target_block_id(&reloaded, "Edited Target") }));
    }

    #[test]
    fn source_editor_direct_save_points_unreviewed_mixer_to_checkout() {
        let mut sources = checkout_sources();
        sources.sources[0].mixers.clear();
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
        let mixer = state.next_id;
        state.blocks.push(create_block(mixer, BlockType::Mixer, create_instance(&BlockSpec::of(BlockType::Mixer))));
        state.connections.push(Connection { from: input_block_id(&state, "one"), to: mixer });

        let error = editor_state_to_sources_config(&state).expect_err("the Mixer definition has not been reviewed");
        assert!(error.contains("checkout") && !error.contains("Source key"), "{error}");
    }

    #[test]
    fn source_editor_can_save_after_discarding_a_new_mixer_block() {
        let mut state = loaded_mixer_graph();
        let id = state.next_id;
        let spec = BlockSpec::of(BlockType::Mixer);
        state.blocks.push(create_block(id, BlockType::Mixer, create_instance(&spec)));
        state.next_id += 1;
        assert!(state.remove_block(id));
        let saved = editor_state_to_sources_config(&state).expect("discarding an unsaved block must not block save");
        assert_eq!(saved.sources, mixer_sources().sources);
    }

    #[test]
    fn source_editor_does_not_rebind_recycled_target_id_after_mixer_targets_are_deleted() {
        let mut state = loaded_mixer_graph();
        let bound = target_block_id(&state, "bound");
        let mut ids = vec![bound, target_block_id(&state, "plain")];
        let outputs: Vec<_> =
            state.connections.iter().filter(|conn| ids.contains(&conn.from)).map(|conn| conn.to).collect();
        ids.extend(outputs);
        ids.sort_unstable_by(|a, b| b.cmp(a));
        for id in ids {
            assert!(state.remove_block(id));
        }
        assert_eq!(
            target_block_id(&state, "separate"),
            bound,
            "the surviving Target reuses the deleted canvas address"
        );

        let saved = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(
            saved.sources,
            mixer_sources().sources,
            "deleting/reindexing Mixer Source targets must not drop or rebind any Target"
        );
    }

    #[test]
    fn source_editor_rejects_bound_clone_even_with_original_inputs() {
        let mut state = loaded_mixer_graph();
        let bound = target_block_id(&state, "bound");
        state.selection.selected_blocks = HashSet::from([bound]);
        assert!(duplicate_selected_blocks(&mut state));
        let copy = target_block_id(&state, "bound_copy");
        for input in ["second", "first"] {
            state.connections.push(Connection { from: input_block_id(&state, input), to: copy });
        }
        assert!(editor_state_to_sources_config(&state).is_err());
    }

    #[test]
    fn source_editor_keeps_remaining_mixer_target_after_reindex() {
        let mut state = loaded_mixer_graph();
        let plain = target_block_id(&state, "plain");
        assert!(state.remove_block(target_block_id(&state, "bound")));
        assert_eq!(target_block_id(&state, "plain"), plain - 1);

        let saved = editor_state_to_sources_config(&state).unwrap();
        let base = mixer_sources();
        assert_eq!(saved.sources[0].mixers, base.sources[0].mixers);
        assert_eq!(saved.sources[0].targets, base.sources[0].targets[1..]);
        assert_eq!(
            saved.sources[0].targets[0].mixer, base.sources[0].targets[1].mixer,
            "surviving Target Mixer binding is unchanged"
        );
        assert_eq!(saved.sources[1].targets, base.sources[1].targets);
    }

    #[test]
    fn source_editor_plain_source_still_splits_by_target() {
        let mut base = mixer_sources();
        base.sources[0].mixers.clear();
        base.sources[0].targets[0].mixer = None;
        let state = load_editor_graph(Rc::new(AppConfigDto { sources: base.clone(), ..Default::default() }));
        let saved = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(saved.sources.len(), 3);
        for (source, target) in saved.sources.iter().zip(base.sources.iter().flat_map(|source| &source.targets)) {
            assert_eq!(source.inputs, base.sources[0].inputs);
            assert_eq!(source.targets.as_slice(), std::slice::from_ref(target));
            assert_eq!(source.mixers.as_slice(), &[]);
        }
    }

    #[test]
    fn source_editor_preserves_source_key_when_rebuilding_target_after_output_edit() {
        let mut base = mixer_sources();
        base.sources[0].source_key = "persistent-source-key".to_owned();
        let mut state = load_editor_graph(Rc::new(AppConfigDto { sources: base.clone(), ..Default::default() }));
        for block in &mut state.blocks {
            if let BlockInstance::Output(output) = &mut block.instance {
                if let TargetOutputDto::M3u(output) = Rc::make_mut(output) {
                    if output.filename.as_deref() == Some("original.m3u") {
                        output.filename = Some("edited.m3u".into());
                    }
                }
            }
        }
        let saved = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(saved.sources[0].source_key, "persistent-source-key");
        assert_eq!(saved.sources[0].targets.len(), base.sources[0].targets.len());
        assert_eq!(saved.sources[0].mixers, base.sources[0].mixers);
    }

    #[test]
    fn source_editor_preserves_mixer_source_on_output_edit() {
        let base = mixer_sources();
        let mut state = loaded_mixer_graph();
        for block in &mut state.blocks {
            if let BlockInstance::Output(output) = &mut block.instance {
                if let TargetOutputDto::M3u(output) = Rc::make_mut(output) {
                    if output.filename.as_deref() == Some("original.m3u") {
                        output.filename = Some("edited.m3u".into());
                    }
                }
            }
        }

        let saved = editor_state_to_sources_config(&state).unwrap();

        let mut expected = base.sources.clone();
        let TargetOutputDto::M3u(output) = &mut expected[0].targets[0].output[1] else { panic!("fixture output") };
        output.filename = Some("edited.m3u".into());
        assert_eq!(saved.sources.len(), 2, "the Mixer Source stays together; the plain Source stays separate");
        assert_eq!(saved.sources, expected);
    }

    #[test]
    fn source_editor_preserves_yaml_curation_when_rebuilding_target_outputs() {
        let target: ConfigTargetDto = serde_json::from_value(serde_json::json!({"name": "discovery", "curation": {"enabled": false, "catalog_selection": "curated", "tmdb": {"enabled": false, "api": {"access_token": "test-token"}, "trending": [
            {"kind": "movie", "time_window": "week", "limit": 37, "category_name": "Saved", "create_xtream_category": false},
            {"kind": "tv", "time_window": "day", "limit": 100, "category_name": "Shows"},
            {"kind": "movie", "time_window": "day", "category_name": "Movies"}
        ]}}})).unwrap();
        let mut state = EditorState::default();
        state.blocks.push(create_block(1, BlockType::Target, BlockInstance::Target(Rc::new(target.clone()))));
        state.blocks.push(create_block(
            2,
            BlockType::OutputXtream,
            create_instance(&BlockSpec::of(BlockType::OutputXtream)),
        ));
        state.connections.push(Connection { from: 1, to: 2 });
        assert!(output_has_target_curation(&state, 2), "disabled declarations still own policy");
        assert!(!output_has_target_curation(&state, 1));
        let result = editor_state_to_sources_config(&state).unwrap();
        let saved = &result.sources[0].targets[0];
        assert_eq!(saved.curation, target.curation);
        assert!(matches!(&saved.output[0], TargetOutputDto::Xtream(output) if output.trakt.is_none()));
        let restored: SourcesConfigDto = serde_json::from_value(serde_json::to_value(&result).unwrap()).unwrap();
        assert_eq!(restored.sources[0].targets[0].curation, target.curation);
    }

    #[test]
    fn mixer_canvas_block_starts_with_a_nameable_draft_identity() {
        let BlockInstance::Mixer { draft_id } = create_instance(&BlockSpec::of(BlockType::Mixer)) else {
            panic!("Mixer tile must create a Mixer instance");
        };
        assert!(draft_id.starts_with("mixer:"), "new Mixer draft identity should reserve the owner separator");
    }

    #[test]
    fn media_server_block_creates_jellyfin_input_type() {
        let BlockInstance::Input(input) = create_instance(&BlockSpec::of(BlockType::InputMediaServer)) else {
            panic!("media_server block should create an input instance");
        };
        assert_eq!(input.input_type, InputType::Jellyfin);
    }

    #[test]
    fn a_plugin_output_tile_creates_a_block_bound_to_its_plugin() {
        let BlockInstance::Output(output) =
            create_instance(&BlockSpec::with_plugin(BlockType::OutputPlugin, "csv-out"))
        else {
            panic!("an output plugin tile creates an output");
        };
        assert!(matches!(output.as_ref(), TargetOutputDto::Plugin(dto) if dto.plugin == "csv-out"));
    }

    #[test]
    fn plugin_output_becomes_a_plugin_output_block() {
        let (instance, block_type) = create_output_instance(&TargetOutputDto::Plugin(PluginTargetOutputDto::default()));

        assert_eq!(block_type, BlockType::OutputPlugin);
        let BlockInstance::Output(output) = instance else { panic!("expected an output instance") };
        assert!(matches!(&*output, TargetOutputDto::Plugin(_)));
    }

    #[test]
    fn plugin_output_block_keeps_its_dto_on_save() {
        let output = PluginTargetOutputDto {
            plugin: "csv-writer".to_string(),
            format: Some("csv".to_string()),
            filename: Some("channels.csv".to_string()),
            plugin_config: serde_json::Map::from_iter([(
                "delimiter".to_string(),
                serde_json::Value::String(";".to_string()),
            )]),
            filter: Some("Group ~ \".*\"".to_string()),
            t_filter: None,
        };
        let mut state = EditorState::default();
        state.blocks.push(create_block(
            1,
            BlockType::Target,
            BlockInstance::Target(Rc::new(ConfigTargetDto { name: "csv".to_string(), ..ConfigTargetDto::default() })),
        ));
        state.blocks.push(create_block(
            2,
            BlockType::OutputPlugin,
            BlockInstance::Output(Rc::new(TargetOutputDto::Plugin(output.clone()))),
        ));
        state.connections.push(Connection { from: 1, to: 2 });

        let saved = editor_state_to_sources_config(&state).unwrap();

        let TargetOutputDto::Plugin(saved_output) = &saved.sources[0].targets[0].output[0] else {
            panic!("plugin output block was not saved as a plugin output")
        };
        assert_eq!(saved_output, &output);
    }

    #[test]
    fn xtream_batch_input_can_publish_to_an_m3u_output() {
        let input = ConfigInputDto { name: "batch".into(), url: "batch://accounts.csv".into(), ..Default::default() };
        let m3u =
            TargetOutputDto::M3u(M3uTargetOutputDto { filename: Some("playlist.m3u".into()), ..Default::default() });
        let (instance, kind) = create_output_instance(&m3u);
        let state = EditorState {
            blocks: vec![
                create_block(1, BlockType::InputXtream, BlockInstance::Input(Rc::new(input))),
                create_block(2, BlockType::Target, BlockInstance::Target(Rc::new(ConfigTargetDto::default()))),
                create_block(3, kind, instance),
            ],
            connections: vec![Connection { from: 1, to: 2 }, Connection { from: 2, to: 3 }],
            ..Default::default()
        };

        let saved = editor_state_to_sources_config(&state).unwrap();
        assert_eq!(saved.inputs[0].input_type, InputType::XtreamBatch);
        assert_eq!(saved.sources[0].inputs, ["batch".into()]);
        assert_eq!(saved.sources[0].targets[0].output, [m3u]);
    }

    #[test]
    fn media_server_block_normalization_preserves_input_type() {
        let cases = [InputType::Emby, InputType::Jellyfin];

        for expected_input_type in cases {
            let mut input = ConfigInputDto {
                input_type: expected_input_type,
                url: "batch://should-not-convert-media-server".to_string(),
                ..ConfigInputDto::default()
            };

            normalize_input_type_by_url(&mut input, BlockType::InputMediaServer);

            assert_eq!(input.input_type, expected_input_type);
        }

        // Non-media-server input defaults to Jellyfin
        let mut non_ms = ConfigInputDto {
            input_type: InputType::Xtream,
            url: "http://example.com/stream".to_string(),
            ..ConfigInputDto::default()
        };
        normalize_input_type_by_url(&mut non_ms, BlockType::InputMediaServer);
        assert_eq!(non_ms.input_type, InputType::Jellyfin);
    }

    #[test]
    fn media_server_inputs_round_trip_through_editor_preserving_type() {
        for input_type in [InputType::Emby, InputType::Jellyfin] {
            let input = ConfigInputDto {
                name: format!("{input_type}-source").into(),
                url: format!("http://localhost:8096/{input_type}"),
                media_server: Some(shared::model::MediaServerInputConfigDto {
                    token: Some("secret-token".to_string()),
                    libraries: vec![shared::model::MediaServerLibrarySelector::Name("Movies".to_string())],
                    ..shared::model::MediaServerInputConfigDto::default()
                }),
                ..ConfigInputDto::new_with_type(input_type)
            };

            // Loading from config: InputType -> BlockType
            let block_type = BlockType::from(input.input_type);
            assert_eq!(block_type, BlockType::InputMediaServer);

            let mut state = EditorState::default();
            state.blocks.push(create_block(1, block_type, BlockInstance::Input(Rc::new(input.clone()))));
            state.blocks.push(create_block(
                2,
                BlockType::Target,
                BlockInstance::Target(Rc::new(ConfigTargetDto {
                    name: "test-target".to_string(),
                    ..ConfigTargetDto::default()
                })),
            ));
            state.connections.push(Connection { from: 1, to: 2 });

            let saved = editor_state_to_sources_config(&state).unwrap();
            assert_eq!(saved.inputs.len(), 1);
            assert_eq!(saved.inputs[0].input_type, input_type);
            assert_eq!(saved.inputs[0].name, input.name);
            assert_eq!(saved.inputs[0].url, input.url);
            assert_eq!(saved.inputs[0].media_server, input.media_server);
        }
    }

    #[test]
    fn layout_places_mixers_between_inputs_and_targets_without_moving_existing_blocks() {
        let mut sources = mixer_sources();
        for mixer in &mut sources.sources[0].mixers {
            mixer.targets = vec!["bound".into()];
        }
        let mut baseline = sources.clone();
        baseline.sources[0].mixers.clear();
        let arrange = |sources| {
            let mut graph = load_editor_graph(Rc::new(AppConfigDto { sources, ..Default::default() }));
            layout(&mut graph.blocks, &graph.connections);
            graph
        };
        let baseline = arrange(baseline);
        let graph = arrange(sources);
        for block in &baseline.blocks {
            assert_eq!(graph.get_block(block.id).unwrap().position, block.position);
        }

        let input_x = graph.get_block(input_block_id(&graph, "first")).unwrap().position.0;
        let target_x = graph.get_block(target_block_id(&graph, "bound")).unwrap().position.0;
        let positions: Vec<_> =
            graph.blocks.iter().filter(|block| block.block_type.is_mixer()).map(|block| block.position).collect();
        assert_eq!(positions.len(), 2);
        for (x, y) in &positions {
            assert!(*x >= input_x + BLOCK_WIDTH && *x + BLOCK_WIDTH <= target_x, "Mixer fits between both columns");
            assert!(*y > 0.0, "Mixer is positioned on the canvas instead of at the origin");
        }
        assert!(
            (positions[0].1 - positions[1].1).abs() >= BLOCK_HEIGHT + BLOCK_HEADER_HEIGHT + BLOCK_PORT_HEIGHT,
            "Mixers wired to the same Target do not overlap"
        );
    }

    #[test]
    fn initial_layout_view_matches_manual_layout_origin() {
        assert_eq!(initial_layout_view_transform(), ((0.0, 0.0), 1.0));
    }

    #[test]
    fn start_canvas_pan_and_pan_canvas_update_offsets_and_positions() {
        let mut state = EditorState {
            blocks: vec![
                Block {
                    id: 1,
                    loaded_id: None,
                    block_type: BlockType::InputXtream,
                    position: (10.0, 20.0),
                    instance: create_instance(&BlockSpec::of(BlockType::InputXtream)),
                },
                Block {
                    id: 2,
                    loaded_id: None,
                    block_type: BlockType::InputXtream,
                    position: (30.0, 40.0),
                    instance: create_instance(&BlockSpec::of(BlockType::InputXtream)),
                },
            ],
            ..EditorState::default()
        };

        start_canvas_pan(&mut state, 100.0, 200.0);
        assert!(state.is_panning);
        assert_eq!(state.pan_start, (100.0, 200.0));

        let params = pan_canvas(&mut state, 150.0, 260.0);
        assert_eq!(state.canvas_offset, (50.0, 60.0));
        assert_eq!(state.pan_start, (150.0, 260.0));
        assert_eq!(params.3, vec![(1, (10.0, 20.0)), (2, (30.0, 40.0))]);
    }

    #[test]
    fn start_block_drag_handles_single_drag_and_group_drag_params() {
        let mut state = EditorState {
            blocks: vec![
                Block {
                    id: 1,
                    loaded_id: None,
                    block_type: BlockType::InputXtream,
                    position: (100.0, 100.0),
                    instance: create_instance(&BlockSpec::of(BlockType::InputXtream)),
                },
                Block {
                    id: 2,
                    loaded_id: None,
                    block_type: BlockType::InputXtream,
                    position: (200.0, 200.0),
                    instance: create_instance(&BlockSpec::of(BlockType::InputXtream)),
                },
            ],
            ..EditorState::default()
        };

        // Start dragging block 1 without ctrl (touch or regular click)
        start_block_drag(&mut state, 1, (110.0, 115.0), false);
        assert_eq!(state.drag.block_id, Some(1));
        assert_eq!(state.drag.drag_offset, (10.0, 15.0));
        assert!(state.selection.selected_blocks.contains(&1));
        assert_eq!(state.selection.group_anchor_mouse, (110.0, 115.0));
        assert_eq!(state.selection.group_initial_positions, vec![(1, (100.0, 100.0))]);

        // Computing drag move parameters
        let drag_params = compute_drag_move_params(&state, 150.0, 160.0);
        assert_eq!(drag_params, Some((150.0, 160.0, (110.0, 115.0), vec![(1, (100.0, 100.0))])));
    }

    #[test]
    fn start_block_drag_handles_ctrl_selection_toggle() {
        let mut state = EditorState {
            blocks: vec![
                Block {
                    id: 1,
                    loaded_id: None,
                    block_type: BlockType::InputXtream,
                    position: (100.0, 100.0),
                    instance: create_instance(&BlockSpec::of(BlockType::InputXtream)),
                },
                Block {
                    id: 2,
                    loaded_id: None,
                    block_type: BlockType::InputXtream,
                    position: (200.0, 200.0),
                    instance: create_instance(&BlockSpec::of(BlockType::InputXtream)),
                },
            ],
            ..EditorState::default()
        };

        // Select block 1
        start_block_drag(&mut state, 1, (105.0, 105.0), false);
        assert_eq!(state.selection.selected_blocks, HashSet::from([1]));

        // Ctrl-click block 2 adds it to selection
        start_block_drag(&mut state, 2, (205.0, 205.0), true);
        assert_eq!(state.selection.selected_blocks, HashSet::from([1, 2]));

        // Ctrl-click block 1 removes it from selection
        start_block_drag(&mut state, 1, (105.0, 105.0), true);
        assert_eq!(state.selection.selected_blocks, HashSet::from([2]));
    }

    #[test]
    fn clear_active_interaction_resets_panning_dragging_selection_and_pinch() {
        let mut state = EditorState { is_panning: true, pinch_distance: Some(42.0), ..EditorState::default() };
        state.drag.block_id = Some(1);
        state.selection.is_selecting = true;

        assert!(clear_active_interaction(&mut state));
        assert!(!state.is_panning);
        assert!(state.drag.block_id.is_none());
        assert!(!state.selection.is_selecting);
        assert!(state.pinch_distance.is_none());

        // Calling again with no active interaction returns false
        assert!(!clear_active_interaction(&mut state));
    }
}
