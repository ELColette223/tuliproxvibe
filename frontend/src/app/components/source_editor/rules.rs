use crate::app::components::{Block, BlockInstance, BlockType, Connection};

/// Determines whether two blocks can be connected based on explicit editor rules.
/// Allowed: Input -> Source-local Mixer -> Target, or Input -> Target, then Target -> Output.
/// Mixer is an overlay and does not remove the direct Input -> Target connection.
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
    let mixer_is_bound_to_source = |mixer: &Block, source_block: &Block| {
        let BlockInstance::Mixer(source_index) = &mixer.instance else { return false };
        *source_index == usize::MAX
            || blocks.iter().any(|block| {
                block.block_type.is_mixer()
                    && matches!(&block.instance, BlockInstance::Mixer(index) if index == source_index)
                    && connections.iter().any(|connection| {
                        connection.to == block.id
                            && blocks.iter().any(|candidate| {
                                candidate.id == connection.from
                                    && candidate.block_type.is_input()
                                    && candidate.loaded_id == source_block.loaded_id
                            })
                    })
            })
    };
    let is_source_mixer_link = (from_block.block_type.is_input()
        && to_block.block_type.is_mixer()
        && mixer_is_bound_to_source(to_block, from_block))
        || (from_block.block_type.is_mixer()
            && to_block.block_type.is_target()
            && mixer_is_bound_to_source(from_block, to_block));
    if !((from_block.block_type.is_input() && to_block.block_type.is_target())
        || (from_is_target && to_is_output)
        || is_source_mixer_link)
    {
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
        } else if block_type.is_mixer() {
            BlockInstance::Mixer(usize::MAX)
        } else {
            BlockInstance::Input(Rc::new(ConfigInputDto::default()))
        };

        Block { id, loaded_id: None, block_type, position: (0.0, 0.0), instance }
    }

    #[test]
    fn source_mixer_can_attach_to_targets_without_replacing_input_connections() {
        let input = block(1, BlockType::InputXtream);
        let mixer = block(2, BlockType::Mixer);
        let target = block(3, BlockType::Target);
        let blocks = [input.clone(), mixer.clone(), target.clone()];
        let connections = [Connection { from: input.id, to: target.id }, Connection { from: mixer.id, to: target.id }];
        assert!(can_connect(&input, &mixer, &[], &blocks));
        assert!(can_connect(&mixer, &target, &[], &blocks));
        assert!(can_connect(&input, &target, &[], &blocks));
        assert!(!can_connect(&target, &mixer, &[], &blocks));
        assert_eq!(connections.len(), 2);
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
