use crate::app::components::{Block, BlockType, Connection};

/// Determines whether two blocks can be connected based on explicit editor rules.
/// Allowed: Xtream Input -> Mixer, Input -> Target, Target -> Output, Mixer -> Target,
/// Mixer -> Output (every output type).
/// Target can have multiple Inputs.
/// Output can only have one incoming connection.
/// Target and Mixer can connect to:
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
    let from_is_mixer = from_block.block_type.is_mixer();
    let to_is_output = to_block.block_type.is_output();
    let to_is_mixer = to_block.block_type.is_mixer();
    // Only the Xtream input tile (Xtream and Xtream Batch) feeds a Mixer.
    let feeds_mixer = from_block.block_type == BlockType::InputXtream && to_is_mixer;
    // A Mixer is an extra link between a server and its destinations: it feeds
    // Targets and Outputs like an Input does and never takes a Target's place.
    let feeds_target = (from_block.block_type.is_input() || from_is_mixer) && to_block.block_type.is_target();
    let feeds_output = (from_is_target || from_is_mixer) && to_is_output;
    if !(feeds_mixer || feeds_target || feeds_output) {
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

    // Per-upstream output type limits
    if to_is_output {
        let from_id = from_block.id;

        // Count how many connections this Target or Mixer already has to each output type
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
    use shared::model::{ConfigInputDto, ConfigTargetDto, TargetOutputDto, XtreamTargetOutputDto};
    use std::rc::Rc;

    fn block(id: u16, block_type: BlockType) -> Block {
        let instance = if block_type.is_target() {
            BlockInstance::Target(Rc::new(ConfigTargetDto::default()))
        } else if block_type.is_mixer() {
            BlockInstance::Mixer { draft_id: format!("mixer-{id}") }
        } else if block_type.is_output() {
            BlockInstance::Output(Rc::new(TargetOutputDto::Xtream(XtreamTargetOutputDto::default())))
        } else {
            BlockInstance::Input(Rc::new(ConfigInputDto::default()))
        };

        Block { id, loaded_id: None, block_type, position: (0.0, 0.0), instance }
    }

    #[test]
    fn mixer_mixes_inputs_and_feeds_a_target_without_altering_its_publication() {
        let mixer_spec = crate::app::components::BlockSpec::from_drag_data("Mixer");
        assert!(mixer_spec.is_some(), "Mixer must be a canvas tile");
        let source_one_input = block(1, BlockType::InputXtream);
        let source_two_input = block(2, BlockType::InputXtream);
        let target = block(3, BlockType::Target);
        let mixer = block(4, mixer_spec.unwrap().block_type);
        let target_output = block(5, BlockType::OutputXtream);
        let spare_output = block(6, BlockType::OutputM3u);
        let blocks = [
            source_one_input.clone(),
            source_two_input.clone(),
            target.clone(),
            mixer.clone(),
            target_output.clone(),
            spare_output.clone(),
        ];
        let publication = Connection { from: source_one_input.id, to: target.id };
        let target_delivery = Connection { from: target.id, to: target_output.id };
        let mut edges = vec![publication.clone(), target_delivery.clone()];

        assert!(can_connect(&source_one_input, &mixer, &edges, &blocks));
        assert!(
            can_connect(&source_two_input, &mixer, &edges, &blocks),
            "one Mixer accepts Inputs from multiple Sources"
        );
        edges.push(Connection { from: source_one_input.id, to: mixer.id });
        assert!(!can_connect(&source_one_input, &mixer, &edges, &blocks), "duplicate Mixer wire");
        edges.push(Connection { from: source_two_input.id, to: mixer.id });
        assert!(!can_connect(&mixer, &spare_output, &edges, &blocks), "a Mixer cannot bypass the Target");
        assert!(can_connect(&mixer, &target, &edges, &blocks), "a Mixer feeds a Target");
        edges.push(Connection { from: mixer.id, to: target.id });
        assert!(can_connect(&target, &spare_output, &edges, &blocks), "the Target still owns its Outputs");
        assert!(!can_connect(&target, &mixer, &edges, &blocks), "only Inputs feed a Mixer");
        assert!(!can_connect(&target_output, &mixer, &edges, &blocks), "Outputs cannot feed the Mixer");
        assert!(edges.contains(&publication), "original Input → Target publication remains");
        assert!(edges.contains(&target_delivery), "original Target → Output publication remains");
    }

    #[test]
    fn only_xtream_inputs_feed_a_mixer() {
        let xtream = block(1, BlockType::InputXtream);
        let media_server = block(2, BlockType::InputMediaServer);
        let mixer = block(3, BlockType::Mixer);
        let blocks = [xtream.clone(), media_server.clone(), mixer.clone()];

        assert!(can_connect(&xtream, &mixer, &[], &blocks));
        assert!(!can_connect(&media_server, &mixer, &[], &blocks), "only Xtream inputs feed a Mixer");
    }

    #[test]
    fn mixer_feeds_multiple_targets_but_never_an_output_directly() {
        let input = block(1, BlockType::InputXtream);
        let mixer = block(2, BlockType::Mixer);
        let other_mixer = block(3, BlockType::Mixer);
        let first_target = block(4, BlockType::Target);
        let second_target = block(5, BlockType::Target);
        let outputs = [
            block(6, BlockType::OutputXtream),
            block(7, BlockType::OutputM3u),
            block(8, BlockType::OutputHdHomeRun),
            block(9, BlockType::OutputStrm),
            block(10, BlockType::OutputPlugin),
        ];
        let mut blocks =
            vec![input.clone(), mixer.clone(), other_mixer.clone(), first_target.clone(), second_target.clone()];
        blocks.extend(outputs.iter().cloned());
        let mut edges = vec![Connection { from: input.id, to: mixer.id }];

        assert!(can_connect(&mixer, &first_target, &edges, &blocks), "a Mixer feeds a Target");
        edges.push(Connection { from: mixer.id, to: first_target.id });
        assert!(!can_connect(&mixer, &first_target, &edges, &blocks), "duplicate Mixer wire");
        assert!(can_connect(&mixer, &second_target, &edges, &blocks), "one Mixer feeds several Targets");
        edges.push(Connection { from: mixer.id, to: second_target.id });
        for output in &outputs {
            assert!(!can_connect(&mixer, output, &edges, &blocks), "a Mixer cannot feed {:?}", output.block_type);
            assert!(can_connect(&first_target, output, &edges, &blocks), "the Target can still feed this Output");
            edges.push(Connection { from: first_target.id, to: output.id });
            assert!(!can_connect(&second_target, output, &edges, &blocks), "an Output has one Target owner");
            for next in &blocks {
                assert!(!can_connect(output, next, &edges, &blocks), "Outputs are terminal");
            }
        }
        assert!(!can_connect(&first_target, &mixer, &edges, &blocks), "Targets never feed a Mixer");
        assert!(!can_connect(&other_mixer, &mixer, &edges, &blocks), "Mixers never feed each other");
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
