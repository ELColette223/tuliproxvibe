use crate::app::components::{Block, BlockType, Connection};

/// Determines whether two blocks can be connected based on explicit editor rules.
/// Allowed: Input -> Target, Target -> Output.
/// Target can have multiple Inputs.
/// Output can only have one Target.
/// Target can connect to:
///   - 1x `OutputM3u`
///   - 1x `OutputXtream`
///   - 1x `OutputHdhomerun`
///   - up to 4x `OutputStrm`
pub fn can_connect(from_block: &Block, to_block: &Block, connections: &[Connection], blocks: &[Block]) -> bool {
    // Prevent self-connection
    if from_block.id == to_block.id {
        return false;
    }

    let from_is_target = from_block.block_type.is_target();
    let to_is_output = to_block.block_type.is_output();
    if !((from_block.block_type.is_input() && to_block.block_type.is_target()) || (from_is_target && to_is_output)) {
        return false;
    }

    // Prevent duplicate connection
    if connections.iter().any(|c| c.from == from_block.id && c.to == to_block.id) {
        return false;
    }

    // Output can have only one incoming connection
    if to_is_output {
        let has_input_already = connections.iter().any(|c| c.to == to_block.id);
        if has_input_already {
            return false;
        }
    }

    // Per-target output type limits
    if to_is_output {
        let from_id = from_block.id;

        // Count how many connections this Target already has to each output type
        let mut count_m3u = 0;
        let mut count_xtream = 0;
        let mut count_hdhomerun = 0;
        let mut count_strm = 0;

        for conn in connections.iter().filter(|c| c.from == from_id) {
            if let Some(out_block) = blocks.iter().find(|b| b.id == conn.to) {
                match out_block.block_type {
                    BlockType::OutputM3u => count_m3u += 1,
                    BlockType::OutputXtream => count_xtream += 1,
                    BlockType::OutputHdHomeRun => count_hdhomerun += 1,
                    BlockType::OutputStrm => count_strm += 1,
                    _ => {}
                }
            }
        }

        match to_block.block_type {
            BlockType::OutputM3u if count_m3u >= 1 => return false,
            BlockType::OutputXtream if count_xtream >= 1 => return false,
            BlockType::OutputHdHomeRun if count_hdhomerun >= 1 => return false,
            BlockType::OutputStrm if count_strm >= 4 => return false,
            _ => {}
        }
    }

    // Passed all checks
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::components::BlockInstance;
    use shared::model::{ConfigInputDto, ConfigTargetDto};
    use std::rc::Rc;

    fn block(id: u16, block_type: BlockType) -> Block {
        let instance = if block_type.is_target() {
            BlockInstance::Target(Rc::new(ConfigTargetDto::default()))
        } else {
            BlockInstance::Input(Rc::new(ConfigInputDto::default()))
        };

        Block { id, loaded_id: None, block_type, position: (0.0, 0.0), instance }
    }

    #[test]
    fn xtream_input_can_feed_a_canvas_mixer_without_rewiring_its_target() {
        let spec = crate::app::components::BlockSpec::from_drag_data("Mixer").expect("Mixer must be a canvas tile");
        let input = block(1, BlockType::InputXtream);
        let target = block(2, BlockType::Target);
        let mixer = block(3, spec.block_type);
        let blocks = [input.clone(), target.clone(), mixer.clone()];
        let mut edges = vec![Connection { from: input.id, to: target.id }];
        assert!(can_connect(&input, &mixer, &edges, &blocks));
        edges.push(Connection { from: input.id, to: mixer.id });
        assert!(!can_connect(&input, &mixer, &edges, &blocks), "duplicate Mixer wire");
        assert!(!can_connect(&mixer, &target, &edges, &blocks), "Mixer must not take over the Target");
        assert_eq!(edges[0], Connection { from: input.id, to: target.id });
    }

    #[test]
    fn provider_inputs_connect_to_targets_but_not_to_each_other() {
        let xtream = block(1, BlockType::InputXtream);
        let media = block(2, BlockType::InputMediaServer);
        let target = block(3, BlockType::Target);
        let blocks = [xtream.clone(), media.clone(), target.clone()];

        assert!(can_connect(&xtream, &target, &[], &blocks));
        assert!(can_connect(&media, &target, &[], &blocks));
        assert!(!can_connect(&xtream, &media, &[], &blocks));
        assert!(!can_connect(&media, &xtream, &[], &blocks));
    }
}
