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
    let from_is_mixer = from_block.block_type.is_mixer();
    let to_is_output = to_block.block_type.is_output();
    let to_is_mixer = to_block.block_type.is_mixer();
    if !((from_block.block_type.is_input() && to_is_mixer)
        || (from_block.block_type.is_input() && to_block.block_type.is_target())
        || (from_is_target && to_is_output)
        || (from_is_mixer && to_is_output))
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
    fn mixer_mixes_inputs_and_publishes_to_output_without_altering_target_path() {
        let mixer_spec = crate::app::components::BlockSpec::from_drag_data("Mixer");
        assert!(mixer_spec.is_some(), "Mixer must be a canvas tile");
        let source_one_input = block(1, BlockType::InputXtream);
        let source_two_input = block(2, BlockType::InputXtream);
        let target = block(3, BlockType::Target);
        let mixer = block(4, mixer_spec.unwrap().block_type);
        let target_output = block(5, BlockType::OutputXtream);
        let mixer_output = block(6, BlockType::OutputM3u);
        let blocks = [
            source_one_input.clone(),
            source_two_input.clone(),
            target.clone(),
            mixer.clone(),
            target_output.clone(),
            mixer_output.clone(),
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
        assert!(!can_connect(&mixer, &mixer_output, &edges, &blocks), "Mixer output must be Xtream");
        assert!(!can_connect(&mixer, &target, &edges, &blocks), "Mixer cannot connect to a Target");
        assert!(!can_connect(&target, &mixer, &edges, &blocks), "only Inputs feed a Mixer");
        assert!(!can_connect(&target_output, &mixer, &edges, &blocks), "Outputs cannot feed the Mixer");
        assert!(edges.contains(&publication), "original Input → Target publication remains");
        assert!(edges.contains(&target_delivery), "original Target → Output publication remains");
    }

    #[test]
    fn mixer_can_bind_the_xtream_output_already_owned_by_a_target() {
        let input = block(1, BlockType::InputXtream);
        let target = block(2, BlockType::Target);
        let output = block(3, BlockType::OutputXtream);
        let mixer = block(4, BlockType::Mixer);
        let other_mixer = block(5, BlockType::Mixer);
        let blocks = [input.clone(), target.clone(), output.clone(), mixer.clone(), other_mixer.clone()];
        let mut edges = vec![Connection { from: input.id, to: target.id }, Connection { from: target.id, to: output.id }];

        assert!(
            can_connect(&mixer, &output, &edges, &blocks),
            "a Mixer must bind the existing Target-owned Xtream output without removing Target → Output"
        );
        edges.push(Connection { from: mixer.id, to: output.id });
        assert!(edges.contains(&Connection { from: target.id, to: output.id }));
        assert!(
            !can_connect(&other_mixer, &output, &edges, &blocks),
            "an Xtream output may be bound to only one Mixer"
        );
    }

    #[test]
    fn mixer_can_bind_only_one_target_owned_xtream_output() {
        let input = block(1, BlockType::InputXtream);
        let first_target = block(2, BlockType::Target);
        let first_output = block(3, BlockType::OutputXtream);
        let second_target = block(4, BlockType::Target);
        let second_output = block(5, BlockType::OutputXtream);
        let mixer = block(6, BlockType::Mixer);
        let blocks = [
            input.clone(),
            first_target.clone(),
            first_output.clone(),
            second_target.clone(),
            second_output.clone(),
            mixer.clone(),
        ];
        let mut edges = vec![
            Connection { from: input.id, to: first_target.id },
            Connection { from: first_target.id, to: first_output.id },
            Connection { from: input.id, to: second_target.id },
            Connection { from: second_target.id, to: second_output.id },
        ];

        assert!(can_connect(&mixer, &first_output, &edges, &blocks));
        edges.push(Connection { from: mixer.id, to: first_output.id });
        assert!(
            !can_connect(&mixer, &second_output, &edges, &blocks),
            "a Mixer may bind exactly one Target-owned Xtream output"
        );
        assert!(edges.contains(&Connection { from: first_target.id, to: first_output.id }));
        assert!(edges.contains(&Connection { from: second_target.id, to: second_output.id }));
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
