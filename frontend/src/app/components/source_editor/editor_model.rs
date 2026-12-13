use serde::{Deserialize, Serialize};
use shared::model::{ConfigInputDto, ConfigTargetDto, InputType, MixerDto, TargetOutputDto};
use std::{fmt, rc::Rc};
use yew::{Callback, UseStateHandle};

pub const BLOCK_WIDTH: f32 = 100.0;
pub const BLOCK_HEIGHT: f32 = 50.0;
pub const BLOCK_HEADER_HEIGHT: f32 = 12.0;
pub const BLOCK_PORT_HEIGHT: f32 = 10.0;

// ----------------- Data Models -----------------
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum BlockType {
    InputXtream,
    InputMediaServer,
    Target,
    /// A Mixer Target: a Target that unifies its Xtream Inputs (`targets[].mix`).
    TargetMixer,
    OutputM3u,
    OutputXtream,
    OutputHdHomeRun,
    OutputStrm,
    /// A `type: plugin` output: `TargetOutputDto::Plugin`, bound to an installed
    /// plugin that renders it.
    OutputPlugin,
    Mixer,
}

// Define string constants
impl BlockType {
    pub const INPUT_XTREAM: &'static str = "InputXtream";
    pub const INPUT_MEDIA_SERVER: &'static str = "InputMediaServer";
    pub const INPUT_EMBY: &'static str = "InputEmby";
    pub const INPUT_JELLYFIN: &'static str = "InputJellyfin";
    pub const TARGET: &'static str = "Target";
    pub const TARGET_MIXER: &'static str = "TargetMixer";
    pub const OUTPUT_M3U: &'static str = "OutputM3u";
    pub const OUTPUT_XTREAM: &'static str = "OutputXtream";
    pub const OUTPUT_HDHOMERUN: &'static str = "OutputHdHomeRun";
    pub const OUTPUT_STRM: &'static str = "OutputStrm";
    pub const OUTPUT_PLUGIN: &'static str = "OutputPlugin";
    pub const MIXER: &'static str = "Mixer";
    pub fn is_input(&self) -> bool { matches!(self, Self::InputXtream | Self::InputMediaServer) }

    /// Ordinary Targets and Mixer Targets share the Target column and its Outputs.
    pub fn is_target(&self) -> bool { matches!(self, Self::Target | Self::TargetMixer) }

    pub fn is_mixer_target(&self) -> bool { matches!(self, Self::TargetMixer) }

    /// A Mixer saved by the previous format: a block between Inputs and Targets.
    pub fn is_mixer(&self) -> bool { matches!(self, Self::Mixer) }

    pub fn is_output(&self) -> bool {
        matches!(
            self,
            Self::OutputXtream | Self::OutputM3u | Self::OutputHdHomeRun | Self::OutputStrm | Self::OutputPlugin
        )
    }

    /// A plugin output names the plugin that renders it.
    pub fn is_plugin(&self) -> bool { matches!(self, Self::OutputPlugin) }

    /// Left port — block can receive a connection.
    pub fn has_input_port(&self) -> bool { self.is_target() || self.is_output() || self.is_mixer() }

    /// Right port — block can be the source of a connection.
    pub fn has_output_port(&self) -> bool { self.is_target() || self.is_input() || self.is_mixer() }
}

impl BlockType {
    pub fn from_tile_name(name: &str) -> Option<Self> {
        Some(match name {
            Self::INPUT_XTREAM => Self::InputXtream,
            Self::INPUT_MEDIA_SERVER | Self::INPUT_EMBY | Self::INPUT_JELLYFIN => Self::InputMediaServer,
            Self::TARGET => Self::Target,
            Self::TARGET_MIXER => Self::TargetMixer,
            Self::OUTPUT_M3U => Self::OutputM3u,
            Self::OUTPUT_XTREAM => Self::OutputXtream,
            Self::OUTPUT_HDHOMERUN => Self::OutputHdHomeRun,
            Self::OUTPUT_STRM => Self::OutputStrm,
            Self::OUTPUT_PLUGIN => Self::OutputPlugin,
            _ => return None,
        })
    }
}

impl From<InputType> for BlockType {
    fn from(s: InputType) -> Self {
        match s {
            InputType::XtreamBatch | InputType::Xtream => BlockType::InputXtream,
            InputType::Emby | InputType::Jellyfin => BlockType::InputMediaServer,
        }
    }
}

// Display trait using constants
impl fmt::Display for BlockType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            BlockType::InputXtream => Self::INPUT_XTREAM,
            BlockType::InputMediaServer => Self::INPUT_MEDIA_SERVER,
            BlockType::Target => Self::TARGET,
            BlockType::TargetMixer => Self::TARGET_MIXER,
            BlockType::OutputM3u => Self::OUTPUT_M3U,
            BlockType::OutputXtream => Self::OUTPUT_XTREAM,
            BlockType::OutputHdHomeRun => Self::OUTPUT_HDHOMERUN,
            BlockType::OutputStrm => Self::OUTPUT_STRM,
            BlockType::OutputPlugin => Self::OUTPUT_PLUGIN,
            BlockType::Mixer => Self::MIXER,
        };
        write!(f, "{s}")
    }
}
pub(crate) type BlockId = u16;

/// What a sidebar tile adds: a block type and, for a plugin tile, the plugin
/// the new output runs on.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockSpec {
    pub block_type: BlockType,
    /// Only for [`BlockType::is_plugin`] types; `None` adds a plugin block with
    /// no plugin chosen yet.
    pub plugin: Option<String>,
}

impl BlockSpec {
    pub const fn of(block_type: BlockType) -> Self { Self { block_type, plugin: None } }

    pub fn with_plugin(block_type: BlockType, plugin_id: &str) -> Self {
        Self { block_type, plugin: block_type.is_plugin().then(|| plugin_id.to_string()) }
    }

    /// The `text/plain` payload of a sidebar drag: `InputXtream`, or
    /// `OutputPlugin:csv-out` for a plugin tile. A plugin id never holds a
    /// `:`, so the first one splits.
    pub fn to_drag_data(&self) -> String {
        match &self.plugin {
            Some(plugin_id) => format!("{}:{plugin_id}", self.block_type),
            None => self.block_type.to_string(),
        }
    }

    /// The inverse of [`Self::to_drag_data`]. A plugin id on a block type that
    /// takes none, or a blank one, is dropped. Unknown tiles are ignored.
    pub fn from_drag_data(data: &str) -> Option<Self> {
        let (block_type, plugin_id) = data.split_once(':').unwrap_or((data, ""));
        let block_type = BlockType::from_tile_name(block_type.trim())?;
        let plugin_id = plugin_id.trim();
        Some(if plugin_id.is_empty() { Self::of(block_type) } else { Self::with_plugin(block_type, plugin_id) })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Block {
    pub id: BlockId,
    /// Identity in this graph's load snapshot, independent of the current canvas index and DTO ID.
    #[serde(skip)]
    pub(crate) loaded_id: Option<BlockId>,
    pub block_type: BlockType,
    pub position: (f32, f32),
    pub instance: BlockInstance,
}

impl Block {
    /// Liefert die Bounding-Box des Blocks unter Berücksichtigung der Canvas-Verschiebung.
    pub fn bounds(&self, canvas_offset: (f32, f32), zoom_factor: f32) -> (f32, f32, f32, f32) {
        let (ox, oy) = canvas_offset;
        let bx = (self.position.0 * zoom_factor) + ox;
        let by = (self.position.1 * zoom_factor) + oy;
        let b_left = bx;
        let b_top = by;
        let b_right = bx + (BLOCK_WIDTH * zoom_factor);
        let b_bottom = by + ((BLOCK_HEIGHT + BLOCK_HEADER_HEIGHT + BLOCK_PORT_HEIGHT) * zoom_factor);
        (b_left, b_top, b_right, b_bottom)
    }

    /// Prüft, ob der Block von einem Auswahlrechteck getroffen wird.
    pub fn intersects_rect(
        &self,
        rect_start: (f32, f32),
        rect_end: (f32, f32),
        canvas_offset: (f32, f32),
        zoom_factor: f32,
    ) -> bool {
        let (b_left, b_top, b_right, b_bottom) = self.bounds(canvas_offset, zoom_factor);

        // Rechteck normalisieren
        let (x1, y1) = rect_start;
        let (x2, y2) = rect_end;
        let r_left = x1.min(x2);
        let r_top = y1.min(y2);
        let r_right = x1.max(x2);
        let r_bottom = y1.max(y2);

        b_right >= r_left && b_left <= r_right && b_bottom >= r_top && b_top <= r_bottom
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Connection {
    pub from: BlockId,
    pub to: BlockId,
}

#[derive(Clone, Copy, PartialEq)]
pub enum PortStatus {
    Valid,
    Invalid,
    Inactive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum BlockInstance {
    Input(Rc<ConfigInputDto>),
    Target(Rc<ConfigTargetDto>),
    Output(Rc<TargetOutputDto>),
    Mixer { draft_id: String },
}

/// A form submission is only valid while its canvas address has not been recycled.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct BlockFormToken {
    pub block_id: BlockId,
    pub address_epoch: u64,
}

#[derive(Clone, PartialEq)]
pub(crate) enum EditMode {
    Inactive,
    Active(Block, BlockFormToken),
}

#[derive(Clone, PartialEq)]
pub struct MixerCheckoutSelection {
    /// The Mixer Target this checkout edits; `None` for a Mixer saved by the previous format.
    pub(crate) target_block: Option<BlockFormToken>,
    pub draft_id: String,
    pub source_index: Option<usize>,
    pub connected_inputs: Vec<std::sync::Arc<str>>,
    pub is_existing: bool,
    pub initial_mixer: MixerDto,
    pub(crate) source_revision: Option<String>,
}

#[derive(Clone)]
pub struct SourceEditorContext {
    pub(crate) on_form_change: Callback<(BlockFormToken, BlockInstance)>,
    pub open_target_bouquet: Callback<String>,
    pub bouquet_revision: u64,
    pub output_curation_managed: bool,
    pub(crate) edit_mode: UseStateHandle<EditMode>,
    pub allow_write: bool,
    pub selected_source_mixer: UseStateHandle<Option<MixerCheckoutSelection>>,
    pub close_source_mixer: Callback<()>,
    pub(crate) save_reviewed_mixer: Callback<(MixerCheckoutSelection, MixerDto), Result<(), String>>,
    /// Opens the ordinary Target form of a Mixer Target (filter, sort, mapping, name).
    pub(crate) open_target_options: Callback<BlockId>,
    pub(crate) saving_sources: bool,
}

impl PartialEq for SourceEditorContext {
    fn eq(&self, _other: &Self) -> bool { false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_specs_round_trip_through_the_drag_payload() {
        let plain = BlockSpec::of(BlockType::InputXtream);
        assert_eq!(plain.to_drag_data(), "InputXtream");
        assert_eq!(BlockSpec::from_drag_data("InputXtream"), Some(plain));

        let output = BlockSpec::with_plugin(BlockType::OutputPlugin, "csv-out");
        assert_eq!(BlockSpec::from_drag_data(&output.to_drag_data()), Some(output));
    }

    #[test]
    fn removed_input_tiles_are_not_accepted_as_drag_payloads() {
        for payload in [
            "InputM3u",
            "InputLibrary",
            "InputStalker",
            "InputStaged",
            "InputPlex",
            "InputSilo",
            "InputPlugin:youtube-input",
        ] {
            assert!(BlockSpec::from_drag_data(payload).is_none(), "{payload}");
        }
    }

    #[test]
    fn a_plugin_id_only_sticks_to_plugin_blocks() {
        assert_eq!(BlockSpec::with_plugin(BlockType::InputXtream, "x").plugin, None);
        assert_eq!(BlockSpec::from_drag_data("InputXtream:x"), Some(BlockSpec::of(BlockType::InputXtream)));
        assert_eq!(BlockSpec::from_drag_data("OutputPlugin:  "), Some(BlockSpec::of(BlockType::OutputPlugin)));
        assert_eq!(BlockSpec::from_drag_data("OutputPlugin"), Some(BlockSpec::of(BlockType::OutputPlugin)));
        assert!(BlockType::OutputPlugin.is_plugin());
        assert!(!BlockType::InputXtream.is_plugin() && !BlockType::Target.is_plugin());
    }

    #[test]
    fn mixer_tile_creates_a_target_that_keeps_the_target_ports() {
        let spec = BlockSpec::from_drag_data("TargetMixer").expect("Mixer tile");
        assert_eq!(spec.block_type, BlockType::TargetMixer);
        assert!(spec.block_type.is_target() && spec.block_type.is_mixer_target());
        assert!(!spec.block_type.is_mixer(), "the Mixer no longer sits between Inputs and Targets");
        assert!(spec.block_type.has_input_port() && spec.block_type.has_output_port());
        assert_eq!(spec.to_drag_data(), "TargetMixer");
    }

    #[test]
    fn media_server_input_types_map_to_media_server_block() {
        assert_eq!(BlockType::from(InputType::Emby), BlockType::InputMediaServer);
        assert_eq!(BlockType::from(InputType::Jellyfin), BlockType::InputMediaServer);
    }

    #[test]
    fn provider_blocks_can_feed_targets_but_have_no_incoming_port() {
        for kind in [BlockType::InputXtream, BlockType::InputMediaServer] {
            assert!(kind.is_input());
            assert!(kind.has_output_port());
            assert!(!kind.has_input_port());
        }
    }

    #[test]
    fn legacy_block_type_strings_map_to_media_server() {
        assert_eq!(BlockType::from_tile_name("InputMediaServer"), Some(BlockType::InputMediaServer));
        assert_eq!(BlockType::from_tile_name("InputEmby"), Some(BlockType::InputMediaServer));
        assert_eq!(BlockType::from_tile_name("InputJellyfin"), Some(BlockType::InputMediaServer));
    }
}
