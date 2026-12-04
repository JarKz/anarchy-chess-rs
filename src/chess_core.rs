use std::num::NonZeroU32;

use bevy::{
    ecs::system::SystemParam,
    platform::collections::{HashMap, HashSet},
    prelude::*,
};
use bevy_resvg::{
    effects::components::{SvgSize, Unit},
    raster::component::Svg,
    vector::asset::SvgAsset,
};
use derive_more::Display;
use priority_queue::PriorityQueue;
use serde::Deserialize;

use crate::{
    animation_functions::EaseInCubic,
    chess_core::{
        board::{
            AsIndex, BoardCell, BoardGeometry, CellPosition, ChessBoardPlugin, Column, Label, Row,
        },
        pieces::{
            CandidateMove, ChessPiece, ChessPieceColor, ChessPiecesPlugin, ChessVocabulary,
            PiecesResourceState, Position, Value, Vector,
        },
        pointer_interaction::{PointerInteractionPlugin, TriggerRippleEffect},
    },
    fen::{self, InitialGameInformation},
    types::dag::{DependencyGraph, DirectedAcyclicGraph, Get, NodeId, TopologicalExecutor},
};

pub mod board;
pub mod pieces;
pub mod pointer_interaction;

const BOARD_Z: f32 = 0.0;
const BOARD_MARKS_Z: f32 = 0.1;
const OUTLINE_MARK_Z: f32 = 0.2;
const PIECE_Z: f32 = 0.3;
const DRAGGING_PIECE_Z: f32 = 0.4;
const HIGHLIGHT_ARROW_Z: f32 = 0.5;
const REQUEST_UI_Z: f32 = 0.8;

pub struct ChessCorePlugin {}

impl Plugin for ChessCorePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BoardEntities>()
            .init_resource::<ChessGameEngine>()
            .init_state::<BoardInputState>()
            .init_resource::<MovingPieces>()
            .add_plugins(ChessBoardPlugin)
            .add_plugins(ChessPiecesPlugin)
            .add_plugins(PointerInteractionPlugin)
            .add_systems(OnEnter(PiecesResourceState::Ready), setup_board)
            .add_systems(Update, initial_chess_piece_resize)
            .add_systems(
                Update,
                resize_pieces_on_board_resize.run_if(resource_changed::<BoardGeometry>),
            )
            .add_systems(
                Update,
                (
                    increment_moved_pieces,
                    animate_piece,
                    decrement_moved_pieces,
                ),
            )
            .add_observer(process_moves)
            .add_systems(
                Update,
                process_changes.run_if(resource_exists_and_changed::<ChangeProcessor>),
            );
    }
}

#[derive(Resource, Default)]
struct BoardEntities {
    labels: HashMap<Label, Entity>,
    cells: HashMap<BoardCell, Entity>,
    pieces: HashMap<BoardCell, Entity>,
}

impl BoardEntities {
    fn spawn_piece(
        &mut self,
        at: &BoardCell,
        piece: &ChessPiece,
        board_geometry: &BoardGeometry,
        chess_vocabulary: &ChessVocabulary,
        commands: &mut Commands,
    ) {
        let translation = board_geometry.cell_position(at);
        let chess_piece_asset = chess_vocabulary.load_piece_asset(&piece.name).unwrap();

        self.pieces.insert(
            at.clone(),
            commands
                .spawn((
                    at.clone(),
                    ChessPieceBundle::new(
                        piece.clone(),
                        chess_piece_asset.images.resolve_color(&piece.color),
                    ),
                    Transform::from_translation(translation.extend(PIECE_Z))
                        .with_scale(Vec3::splat(board_geometry.cell_size())),
                ))
                .id(),
        );
    }
}

#[derive(Bundle)]
struct ChessPieceBundle {
    chess_piece: ChessPiece,
    svg_handle: Svg,
    svg_size: SvgSize,
}

impl ChessPieceBundle {
    pub fn new(piece: ChessPiece, handle: Handle<SvgAsset>) -> Self {
        const DEFAULT_PIECE_SIZE: u32 = 256;

        Self {
            chess_piece: piece,
            svg_handle: Svg(handle),
            svg_size: SvgSize::both(Unit::pixels(DEFAULT_PIECE_SIZE)),
        }
    }
}

/// Since pieces displayed by SVG (using [bevy_resvg]), it's impossible to set a correct custom size
/// of sprite. Therefore need to apply when a sprite added to a piece as component, allowing us to
/// fix the custom size of the sprite.
fn initial_chess_piece_resize(sprites: Query<&mut Sprite, (With<ChessPiece>, Added<Sprite>)>) {
    for mut sprite in sprites {
        sprite.custom_size = Some(Vec2::splat(1.0));
    }
}

#[derive(States, Default, Debug, PartialEq, Eq, Hash, Clone)]
pub enum BoardInputState {
    #[default]
    AwaitingInput,
    ProcessingMoves,
}

#[derive(Resource, Default)]
struct MovingPieces {
    total: usize,
}

#[derive(Event)]
pub struct ProcessMoves {
    move_info: MoveInfo,
    origin_cell: BoardCell,
    origin_piece_translation: Option<Vec2>,
}

#[derive(Resource)]
struct ChangeProcessor {
    executor: TopologicalExecutor<NodeId, Change>,

    origin_cell: BoardCell,
    origin_piece_translation: Option<Vec2>,
}

fn process_moves(event: On<ProcessMoves>, mut commands: Commands) {
    commands.insert_resource(ChangeProcessor {
        executor: event
            .move_info
            .changes
            .clone()
            .into_reverse_topological_executor()
            .expect("The dependency graph expected to be correct"),

        origin_cell: event.origin_cell.clone(),
        origin_piece_translation: event.origin_piece_translation,
    });
}

fn process_changes(
    mut commands: Commands,
    mut change_processor: ResMut<ChangeProcessor>,

    board_geometry: Res<BoardGeometry>,
    mut board_entities: ResMut<BoardEntities>,

    chess_vocabulary: ChessVocabulary,
) {
    let Some(batch) = change_processor.executor.next_batch() else {
        commands.remove_resource::<ChangeProcessor>();
        return;
    };

    for change in batch {
        match change.kind {
            ChangeKind::PieceMoved { from, to } => {
                let Some(piece) = board_entities.pieces.remove(&from) else {
                    return;
                };

                debug_assert!(board_entities.pieces.insert(to.clone(), piece).is_none());
                commands.entity(piece).insert(to.clone());

                commands.entity(piece).insert(PieceMoveAnimation {
                    execution_id: change.id,

                    origin: if from == change_processor.origin_cell {
                        change_processor
                            .origin_piece_translation
                            .unwrap_or_else(|| board_geometry.cell_position(&from))
                    } else {
                        board_geometry.cell_position(&from)
                    },
                    target_cell: to.clone(),
                    elapsed: 0.0,
                    duration: 0.3,
                });
            }
            ChangeKind::PieceRemoved { from, .. } => {
                let Some(piece) = board_entities.pieces.remove(&from) else {
                    return;
                };

                commands.entity(piece).despawn();

                if let Some(id) = change.id {
                    change_processor.executor.mark_executed(&id);
                }
            }
            ChangeKind::PieceAdded { piece, to } => {
                board_entities.spawn_piece(
                    &to,
                    &piece,
                    &board_geometry,
                    &chess_vocabulary,
                    &mut commands,
                );

                if let Some(id) = change.id {
                    change_processor.executor.mark_executed(&id);
                }
            }
            ChangeKind::AddedState { .. }
            | ChangeKind::RemovedState { .. }
            | ChangeKind::ReplacedState { .. } => {
                if let Some(id) = change.id {
                    change_processor.executor.mark_executed(&id);
                }
            }
        }
    }
}

fn setup_board(
    mut commands: Commands,
    mut board_and_pieces: BoardAndPieces,
    mut chess_game_engine: ResMut<ChessGameEngine>,
) {
    let input = "header: orientation=w\n\
                       rnbqkbn1/7P/8/8/8/8/8/RNBQKBNR w KQkq - 0 1";
    let initial_game_information = fen::parse(input).unwrap();

    board_and_pieces.geometry.orientation = initial_game_information.headers.orientation.clone();

    for (cell, piece) in &initial_game_information.pieces {
        board_and_pieces.entities.spawn_piece(
            cell,
            piece,
            &board_and_pieces.geometry,
            &board_and_pieces.chess_vocabulary,
            &mut commands,
        );
    }

    *chess_game_engine = ChessGameEngine::from(initial_game_information);
    chess_game_engine.optimize(&board_and_pieces.chess_vocabulary);
}

/// The chess board can change its dimensions during window resize. Squares and labels of the board
/// are changed independently, and chess pieces are changing separately.
fn resize_pieces_on_board_resize(
    board_geometry: Res<BoardGeometry>,
    pieces: Query<(&BoardCell, &mut Transform), With<ChessPiece>>,
) {
    let piece_size = board_geometry.cell_size();

    for (cell, mut transform) in pieces {
        transform.translation = board_geometry
            .cell_position(cell)
            .extend(transform.translation.z);
        transform.scale = Vec3::splat(piece_size);
    }
}

#[derive(Component)]
pub struct PieceMoveAnimation {
    execution_id: Option<NodeId>,
    origin: Vec2,
    target_cell: BoardCell,
    elapsed: f32,
    duration: f32,
}

fn animate_piece(
    mut commands: Commands,
    mut change_processor: Option<ResMut<ChangeProcessor>>,
    board_geometry: Res<BoardGeometry>,
    animated_pieces: Query<(Entity, &mut PieceMoveAnimation, &mut Transform)>,
    time: Res<Time>,
) {
    let time_delta = time.delta_secs();

    for (piece_entity, mut move_animation, mut transform) in animated_pieces {
        let target = board_geometry.cell_position(&move_animation.target_cell);

        move_animation.elapsed = (move_animation.elapsed + time_delta).min(move_animation.duration);

        let progress = move_animation.elapsed / move_animation.duration;
        let translation =
            move_animation.origin + (target - move_animation.origin) * progress.ease_in_cubic();

        transform.translation = translation.extend(PIECE_Z);

        if move_animation.elapsed == move_animation.duration {
            commands.entity(piece_entity).remove::<PieceMoveAnimation>();
            commands.trigger(TriggerRippleEffect {
                on_cell: move_animation.target_cell.clone(),
            });

            if let Some(id) = &move_animation.execution_id
                && let Some(change_processor) = &mut change_processor
            {
                change_processor.executor.mark_executed(id);
            }
        }
    }
}

fn increment_moved_pieces(
    mut next_state: ResMut<NextState<BoardInputState>>,
    mut moving_pieces: ResMut<MovingPieces>,
    query: Query<(), Added<PieceMoveAnimation>>,
) {
    let initial = moving_pieces.total;
    moving_pieces.total = moving_pieces.total.saturating_add(query.count());

    if initial == 0 && moving_pieces.total > initial {
        next_state.set(BoardInputState::ProcessingMoves);
    }
}

fn decrement_moved_pieces(
    mut next_state: ResMut<NextState<BoardInputState>>,
    mut moving_pieces: ResMut<MovingPieces>,
    mut removed: RemovedComponents<PieceMoveAnimation>,
) {
    let initial = moving_pieces.total;
    moving_pieces.total = moving_pieces.total.saturating_sub(removed.read().count());

    if initial > 0 && moving_pieces.total == 0 {
        next_state.set(BoardInputState::AwaitingInput);
    }
}

#[derive(SystemParam)]
struct BoardAndPieces<'w> {
    geometry: ResMut<'w, BoardGeometry>,
    entities: ResMut<'w, BoardEntities>,
    chess_vocabulary: ChessVocabulary<'w>,
}

/// The chess game engine that provides functionality of managing chess pieces, moves, rules, states
/// and other important things. This structure is responsible to ensure the correctness of the game.
#[derive(Resource, Clone)]
pub struct ChessGameEngine {
    /// The active states at current moment of the game.
    states: ChessGameStates,

    /// The active color tells who is going to move.
    active_color: ChessPieceColor,

    /// The clock of halfmoves since last captrue or pawn advance.
    ///
    /// It was made for 50-move rule.
    halfmove_clock: u32,

    /// The total number of full moves, starting from 1. Increments after each move from the black side.
    fullmove_number: NonZeroU32,

    /// The total number of halfmoves, starting from 1. Increments after each move from any side.
    ///
    /// Despite having [ChessGameEngine::halfmove_clock], this field was made for different purpose
    /// — tracking lifetime of states and ensuring correctness among them.
    ///
    /// This value is more meaningful than [ChessGameEngine::fullmove_number] for internal work,
    /// because it's easier to think about moves of both sides together than calculating from the
    /// fullmove number.
    halfmove_number: NonZeroU32,

    /// The current chess board.
    board: ChessBoard,

    moves: Vec<MoveInfo>,

    optimized_data: OptimizedData,
}

/// The context that is used for `make_move`.
///
/// It groups the most important properties to correctly
/// proccess a move.
pub struct MoveProcessingContext<'w, 'a> {
    origin_cell: BoardCell,
    target_cell: BoardCell,
    request_answers: HashMap<Box<str>, Value>,
    vocabulary: &'a ChessVocabulary<'w>,
}

#[derive(Debug, derive_more::Display)]
#[display("{message}: {kind}")]
pub struct MoveError {
    pub kind: MoveErrorKind,
    pub message: String,
}

#[derive(Debug, derive_more::Display)]
pub enum MoveErrorKind {
    #[display("The piece is missing at {origin_cell}")]
    MissingPieceAtOrigin { origin_cell: BoardCell },

    #[display("The {cell} square is occupied while someone tried to add a piece")]
    AddPieceOnOccupiedSquare { cell: BoardCell },

    #[display(
        "The target cell is out of bounds of the board. Origin cell is at {origin_cell} and the vector is {vector}"
    )]
    OutOfBounds {
        origin_cell: BoardCell,
        vector: Vector,
    },

    #[display("The state key is missing from states: {state_key}")]
    MissingState { state_key: Side<StateName> },

    #[display("The state is invalid: {{ key = {state_key}, value = {state_value} }}")]
    InvalidState {
        state_key: Side<StateName>,
        state_value: StateValue,
    },

    #[display("Given a invalid value to process an action.")]
    InvalidValue { value: Value },
}

impl std::error::Error for MoveError {}

impl ChessGameEngine {
    pub fn make_move(
        &mut self,
        candidate_move: &CandidateMove,
        context: MoveProcessingContext,
    ) -> Result<MoveInfo, MoveError> {
        debug_assert_eq!(candidate_move.target_square, context.target_cell);

        let mut changes = Changes::default();

        let Square::Occupied(piece) = self.board[&context.origin_cell].clone() else {
            return Err(MoveError {
                kind: MoveErrorKind::MissingPieceAtOrigin {
                    origin_cell: context.origin_cell.clone(),
                },
                message: "To make a move, the piece should exist at origin cell".to_string(),
            });
        };

        if let Err(err) =
            self.perform_actions(&piece, &candidate_move.actions, &context, &mut changes)
        {
            self.rollback(changes);
            return Err(err);
        }

        while let Some((name, value)) = self.states.peek() {
            match value.lifetime {
                StateLifetime::Eternal => break,
                StateLifetime::HalfmoveNumber(number) => {
                    if self.halfmove_number >= number {
                        let state_key = name.clone();

                        if let Some(state_value) = self.states.remove(state_key.clone()) {
                            changes.list.push(Change {
                                id: None,
                                kind: ChangeKind::RemovedState {
                                    state_key,
                                    state_value,
                                },
                            })
                        }
                    } else {
                        break;
                    }
                }
            }
        }

        // TODO: increment halfmove clock

        self.halfmove_number = self.halfmove_number.saturating_add(1);
        match self.active_color {
            ChessPieceColor::Black => {
                self.fullmove_number = self.fullmove_number.saturating_add(1);
                self.active_color = ChessPieceColor::White;
            }
            ChessPieceColor::White => {
                self.active_color = ChessPieceColor::Black;
            }
        }

        let move_info = MoveInfo { changes };
        self.moves.push(move_info.clone());
        self.optimize(context.vocabulary);

        Ok(move_info)
    }

    pub fn unmake_move(&mut self, chess_vocabulary: &ChessVocabulary) -> Option<MoveInfo> {
        let move_info = self.moves.pop()?;

        // TODO: reduce the halfmove clock

        match self.active_color {
            ChessPieceColor::Black => {
                self.active_color = ChessPieceColor::White;
            }
            ChessPieceColor::White => {
                self.active_color = ChessPieceColor::Black;
                if self.fullmove_number.get() > 1 {
                    self.fullmove_number = NonZeroU32::new(self.fullmove_number.get() - 1)
                        .expect("The number is greater than 1");
                }
            }
        }

        if self.halfmove_number.get() > 1 {
            self.halfmove_number = NonZeroU32::new(self.halfmove_number.get() - 1)
                .expect("The number is greater than 1");
        }

        for change in move_info
            .changes
            .topological_traverse()
            .expect("The dependency graph expected to be correct")
        {
            self.revert_change(change);
        }

        self.optimize(chess_vocabulary);

        Some(move_info)
    }

    /// Performs actions on the board from chess piece definitions.
    ///
    /// At some moment the action can fail to process and the method
    /// will be aborted. To revert the changes, use [`ChessGameEngine::rollback`]
    /// method. Since all changes are written in sequential order (sorted by topology,
    /// see [`DirectedAcyclicGraph`]), rollback is just revert each change from last
    /// added to first added.
    fn perform_actions(
        &mut self,
        piece: &ChessPiece,
        actions: &pieces::Actions,
        context: &MoveProcessingContext,
        changes: &mut Changes,
    ) -> Result<(), MoveError> {
        let mut skipped_nodes = HashSet::new();
        let mut additional_actions = vec![];

        for action in actions
            .reverse_topological_traverse()
            .expect("The actions are correctly defined")
        {
            match &action.kind {
                pieces::ActionKind::MoveSelf => {
                    // INFO: there's not so much verifications because engine assumes that the move
                    // definition is perfectly valid and check only at debug release.
                    debug_assert!(self.board[&context.target_cell].is_vacant());
                    debug_assert!(self.board[&context.origin_cell].is_occupied());

                    self.board[&context.target_cell] = self.board[&context.origin_cell].take();
                    changes.list.push(Change {
                        id: action.id.clone(),
                        kind: ChangeKind::PieceMoved {
                            from: context.origin_cell.clone(),
                            to: context.target_cell.clone(),
                        },
                    });
                }
                pieces::ActionKind::Move { from, to } => {
                    // INFO: there's not so much verifications because engine assumes that the move
                    // definition is perfectly valid and check only at debug release.
                    debug_assert!(self.board[to].is_vacant());
                    debug_assert!(self.board[from].is_occupied());

                    self.board[to] = self.board[from].take();
                    changes.list.push(Change {
                        id: action.id.clone(),
                        kind: ChangeKind::PieceMoved {
                            from: from.clone(),
                            to: to.clone(),
                        },
                    });
                }
                pieces::ActionKind::RemovePiece(position) => {
                    let target_cell =
                        self.find_position(&context.origin_cell, position, &context.target_cell)?;

                    let Square::Occupied(target_piece) = self.board[&target_cell].take() else {
                        if let Some(id) = &action.id {
                            skipped_nodes.insert(id.clone());
                        }

                        continue;
                    };

                    changes.list.push(Change {
                        id: action.id.clone(),
                        kind: ChangeKind::PieceRemoved {
                            piece: target_piece.clone(),
                            from: target_cell.clone(),
                        },
                    });

                    let asset = context
                        .vocabulary
                        .load_piece_asset(&target_piece.name)
                        .expect("The piece definition expected to be loaded.");

                    additional_actions.push((
                        target_piece.clone(),
                        asset.definition.on_removed.clone(),
                        MoveProcessingContext {
                            origin_cell: target_cell.clone(),
                            target_cell,
                            request_answers: context.request_answers.clone(),
                            vocabulary: context.vocabulary,
                        },
                    ));
                }
                pieces::ActionKind::AddPiece { to, piece: value } => {
                    let target_cell =
                        self.find_position(&context.origin_cell, to, &context.target_cell)?;

                    if self.board[&target_cell].is_occupied() {
                        return Err(MoveError {
                            kind: MoveErrorKind::AddPieceOnOccupiedSquare { cell: target_cell },
                            message: "Someone tried to add a piece to an occupied square"
                                .to_string(),
                        });
                    }

                    let piece = match value {
                        pieces::Value::ChessPiece(chess_piece) => chess_piece,
                        pieces::Value::FromRequest(name) =>
                            if let Some(request_answer) = context.request_answers.get(name)
                                    && let Value::ChessPiece(chess_piece) = request_answer {
                                chess_piece
                            } else {
                                return Err(MoveError {
                                    kind: MoveErrorKind::InvalidValue { value: value.clone() },
                                    message: "The request answer should be a chess piece, but given another value.".to_string()
                                })
                            },
                        _ => return Err(MoveError {
                            kind: MoveErrorKind::InvalidValue { value: value.clone() },
                            message: "Expected either a chess piece or the chess piece from request, but given another value.".to_string()

                        }),
                    };

                    self.board[&target_cell] = Square::Occupied(piece.clone());
                    changes.list.push(Change {
                        id: action.id.clone(),
                        kind: ChangeKind::PieceAdded {
                            piece: piece.clone(),
                            to: target_cell,
                        },
                    });
                }
                pieces::ActionKind::RemoveState(state_key) => {
                    if let Some(state_value) = self.states.remove(state_key.clone()) {
                        changes.list.push(Change {
                            id: action.id.clone(),
                            kind: ChangeKind::RemovedState {
                                state_key: state_key.clone(),
                                state_value,
                            },
                        });
                    } else if let Some(id) = &action.id {
                        skipped_nodes.insert(id.clone());
                    }
                }
                pieces::ActionKind::RemoveStateIf { name, conditions } => {
                    if conditions.iter().all(|condition| {
                        condition.is_met(
                            pieces::ConditionCheckContext {
                                piece,
                                origin_cell: &context.origin_cell,
                                target_cell: &context.target_cell,
                                generation_type: None,
                            },
                            self,
                        )
                    }) && let Some(state_value) = self.states.remove(name.clone())
                    {
                        changes.list.push(Change {
                            id: action.id.clone(),
                            kind: ChangeKind::RemovedState {
                                state_key: name.clone(),
                                state_value,
                            },
                        });
                    } else if let Some(id) = &action.id {
                        skipped_nodes.insert(id.clone());
                    }
                }
                pieces::ActionKind::AddState {
                    name,
                    value,
                    lifetime,
                } => {
                    let state_value = StateValue {
                        value: value
                            .encode_to_string(
                                pieces::ConditionCheckContext {
                                    piece,
                                    origin_cell: &context.origin_cell,
                                    target_cell: &context.target_cell,
                                    generation_type: None,
                                },
                                self,
                            )
                            .into_boxed_str(),
                        lifetime: match lifetime {
                            pieces::StateLifetimeDeclaration::Eternal => StateLifetime::Eternal,
                            pieces::StateLifetimeDeclaration::Halfmoves(halfmoves_count) => {
                                StateLifetime::HalfmoveNumber(
                                    self.halfmove_number.saturating_add(halfmoves_count.get()),
                                )
                            }
                        },
                    };

                    if let Some(old_state_value) =
                        self.states.insert(name.clone(), state_value.clone())
                    {
                        changes.list.push(Change {
                            id: action.id.clone(),
                            kind: ChangeKind::ReplacedState {
                                state_key: name.clone(),
                                old_state_value,
                                new_state_value: state_value,
                            },
                        });
                    } else {
                        changes.list.push(Change {
                            id: action.id.clone(),
                            kind: ChangeKind::AddedState {
                                state_key: name.clone(),
                                state_value,
                            },
                        });
                    }
                }
            }
        }

        changes
            .dependency_graph
            .extend(
                actions
                    .dependency_grap()
                    .clone_with_skipped_nodes(skipped_nodes),
            )
            .expect("Two dependencies graphs expected to be non-overlapping");

        for (target_piece, actions, context) in additional_actions {
            self.perform_actions(&target_piece, &actions, &context, changes)?;
        }

        Ok(())
    }

    /// Reverts all changes that are made in erronous case.
    ///
    /// The changes should be sorted by topology, in other words
    /// they shouldn't be modified after [`ChessGameEngine::perform_actions`]'s
    /// failure.
    ///
    /// In the list the first added change has to be at the begin
    /// of the list, and the last added change as to be at the
    /// end of the list.
    fn rollback(&mut self, changes: Changes) {
        for change in changes.list.into_iter().rev() {
            self.revert_change(&change);
        }
    }

    /// Reverts a particular change in the chess game engine.
    ///
    /// Since revreting is very simple process, it has
    /// extracted into the method.
    fn revert_change(&mut self, change: &Change) {
        match &change.kind {
            ChangeKind::PieceMoved { from, to } => {
                self.board[from] = self.board[to].take();
            }
            ChangeKind::PieceRemoved { piece, from } => {
                self.board[from] = Square::Occupied(piece.clone());
            }
            ChangeKind::PieceAdded { to, .. } => {
                self.board[to].take();
            }
            ChangeKind::AddedState { state_key, .. } => {
                self.states.remove(state_key.clone());
            }
            ChangeKind::RemovedState {
                state_key,
                state_value,
            } => {
                self.states.insert(state_key.clone(), state_value.clone());
            }
            ChangeKind::ReplacedState {
                state_key,
                old_state_value,
                ..
            } => {
                self.states
                    .insert(state_key.clone(), old_state_value.clone());
            }
        }
    }

    fn collect_attack_squares(&mut self, chess_vocabulary: &ChessVocabulary) {
        self.optimized_data.attack_squares.clear();

        for (origin_cell, square) in self.board.squares() {
            let Square::Occupied(chess_piece) = square else {
                continue;
            };

            let Some(asset) = chess_vocabulary.load_piece_asset(&chess_piece.name) else {
                warn!("The asset of chess piece is absent!");
                continue;
            };

            for movement_rule in &asset.definition.movement_rules {
                self.optimized_data.attack_squares.extend(
                    &chess_piece.color,
                    movement_rule.generate_attack_squares(&origin_cell, chess_piece, self),
                );
            }
        }
    }

    fn is_move_legal(
        &mut self,
        origin_cell: &BoardCell,
        candidate_move: &CandidateMove,
        chess_vocabulary: &ChessVocabulary,
    ) -> bool {
        let possible_combinations = cartesian_product(candidate_move.requests.iter().map(
            |request| match &request.kind {
                pieces::RequestKind::SelectPiece { variants } => variants.iter().fold(
                    HashMap::with_capacity(variants.len()),
                    |mut acc, element| {
                        acc.insert(request.name.clone(), element.clone());
                        acc
                    },
                ),
            },
        ));

        for combination in possible_combinations {
            if self
                .make_move(
                    candidate_move,
                    MoveProcessingContext {
                        origin_cell: origin_cell.clone(),
                        target_cell: candidate_move.target_square.clone(),
                        request_answers: combination,
                        vocabulary: chess_vocabulary,
                    },
                )
                .is_err()
            {
                return false;
            }

            let mut is_legal = true;
            let inactive_color = self.active_color.opposite();

            for (cell, square) in self.board.squares() {
                let Square::Occupied(chess_piece) = square else {
                    continue;
                };

                if chess_piece.color != inactive_color {
                    continue;
                }

                let Some(asset) = chess_vocabulary.load_piece_asset(&chess_piece.name) else {
                    warn!("The asset of chess piece is absent!");
                    continue;
                };

                if asset.definition.is_vip
                    && self
                        .optimized_data
                        .attack_squares
                        .is_attacking(&chess_piece.color, &cell)
                {
                    is_legal = false;
                    break;
                }
            }

            self.unmake_move(chess_vocabulary);

            if !is_legal {
                return false;
            }
        }

        true
    }

    pub fn generate_legal_moves(
        &mut self,
        cell: BoardCell,
        chess_vocabulary: &ChessVocabulary,
    ) -> Vec<CandidateMove> {
        let Square::Occupied(piece) = self.board[&cell].clone() else {
            return vec![];
        };

        let Some(asset) = chess_vocabulary.load_piece_asset(&piece.name) else {
            warn!("The asset of chess piece is absent!");
            return vec![];
        };

        let candidates: Vec<_> = asset
            .definition
            .movement_rules
            .iter()
            .flat_map(|movement_rule| movement_rule.generate_candidate_moves(&cell, &piece, self))
            .collect();

        candidates
            .into_iter()
            .filter(|candidate_move| self.is_move_legal(&cell, candidate_move, chess_vocabulary))
            .collect()
    }

    fn find_position(
        &self,
        origin_cell: &BoardCell,
        position: &Position,
        target_square_of_move: &BoardCell,
    ) -> Result<BoardCell, MoveError> {
        match position {
            Position::Square(square) => {
                Self::resolve_square(origin_cell, square, target_square_of_move)
            }
            Position::State(state_key) => {
                let Some(state_value) = self.states.get(state_key.clone()) else {
                    return Err(MoveError {
                        kind: MoveErrorKind::MissingState {
                            state_key: state_key.clone(),
                        },
                        message: "A required state for locating position is absent in registry"
                            .to_string(),
                    });
                };

                let Some(square) = pieces::Square::decode_from_string(&state_value.value) else {
                    return Err(MoveError {
                        kind: MoveErrorKind::InvalidState {
                            state_key: state_key.clone(),
                            state_value: state_value.clone(),
                        },
                        message: "The state value is not the square".to_string(),
                    });
                };

                Self::resolve_square(origin_cell, &square, target_square_of_move)
            }
        }
    }

    /// Resolves a square from [`pieces::Square`] struct.
    ///
    /// Since the [`pieces::Square`] defines arbitrary position
    /// of a specific square, the method's responsibility to
    /// locate it.
    ///
    /// If the resolved square is invalid, the error will be
    /// returned.
    fn resolve_square(
        origin_cell: &BoardCell,
        square: &pieces::Square,
        target_square_of_move: &BoardCell,
    ) -> Result<BoardCell, MoveError> {
        Ok(match square {
            pieces::Square::Origin => origin_cell.clone(),
            pieces::Square::Target => target_square_of_move.clone(),
            pieces::Square::Explicit(board_cell) => board_cell.clone(),
            pieces::Square::OffsetFromOrigin(vector) => {
                let Some(target_cell) = origin_cell.clone() + vector else {
                    return Err(MoveError {
                        kind: MoveErrorKind::OutOfBounds {
                            origin_cell: origin_cell.clone(),
                            vector: *vector,
                        },
                        message: "Tried to get the cell that is out of bounds of the board"
                            .to_string(),
                    });
                };

                target_cell
            }
        })
    }

    fn optimize(&mut self, chess_vocabulary: &ChessVocabulary) {
        self.collect_attack_squares(chess_vocabulary);
    }
}

impl Default for ChessGameEngine {
    fn default() -> Self {
        // INFO: these values are not meaningful and are just defaults.
        // To ensure the correctness use EFEN parser and make the chess engine by it.
        Self {
            states: ChessGameStates::default(),
            active_color: ChessPieceColor::default(),
            halfmove_clock: 0,
            fullmove_number: NonZeroU32::new(1).unwrap(),
            halfmove_number: NonZeroU32::new(1).unwrap(),
            board: ChessBoard::default(),
            moves: vec![],
            optimized_data: OptimizedData::default(),
        }
    }
}

impl From<InitialGameInformation> for ChessGameEngine {
    fn from(information: InitialGameInformation) -> Self {
        let mut states = ChessGameStates::default();

        let halfmove_number = NonZeroU32::new(
            information.fullmove_number.get() * 2
                - if information.active_color == ChessPieceColor::White {
                    1
                } else {
                    0
                },
        )
        .unwrap();

        if information.available_castles.black.king_side {
            states.insert(Side::Black(StateName::kingside_castling()), "true");
        }

        if information.available_castles.black.queen_side {
            states.insert(Side::Black(StateName::queenside_castling()), "true");
        }

        if information.available_castles.white.king_side {
            states.insert(Side::White(StateName::kingside_castling()), "true");
        }

        if information.available_castles.white.queen_side {
            states.insert(Side::White(StateName::queenside_castling()), "true");
        }

        if let Some(en_passant_info) = &information.en_passant_info {
            let side = match en_passant_info.for_side {
                ChessPieceColor::Black => Side::Black,
                ChessPieceColor::White => Side::White,
            };

            states.insert(
                side(StateName::en_passant_target_square()),
                StateValue {
                    value: format!("square:{}", en_passant_info.target_square).into_boxed_str(),
                    lifetime: StateLifetime::HalfmoveNumber(halfmove_number.saturating_add(1)),
                },
            );

            states.insert(
                side(StateName::en_passant_capture_piece()),
                StateValue {
                    value: format!("square:{}", en_passant_info.capture_piece).into_boxed_str(),
                    lifetime: StateLifetime::HalfmoveNumber(halfmove_number.saturating_add(1)),
                },
            );
        }

        Self {
            states,
            active_color: information.active_color,
            halfmove_clock: information.halfmove_clock,
            fullmove_number: information.fullmove_number,
            halfmove_number,
            board: ChessBoard::from(&information.pieces),
            moves: vec![],
            optimized_data: OptimizedData::default(),
        }
    }
}

/// The collection of active states inside of the chess game.
///
/// These states might control piece movement, their capture and other important thing.
/// It's one of alternative ways to describe chess rules instead of hardcoding them.
///
/// Each state is unique by both its belonging side and name.
#[derive(Default, Clone)]
struct ChessGameStates {
    states: PriorityQueue<Side<StateName>, StateValue>,
}

impl ChessGameStates {
    pub fn get<SN>(&self, key: Side<SN>) -> Option<&StateValue>
    where
        SN: Into<StateName>,
    {
        self.states
            .get(&key.map(<SN as Into<StateName>>::into))
            .map(|item| item.1)
    }

    /// Insterts a new state with provided key and value.
    ///
    /// If there's an old value with the same key, it'll be returned.
    fn insert<SN, SV>(&mut self, key: Side<SN>, value: SV) -> Option<StateValue>
    where
        SN: Into<StateName>,
        SV: Into<StateValue>,
    {
        self.states
            .push(key.map(<SN as Into<StateName>>::into), value.into())
    }

    pub fn peek(&self) -> Option<(&Side<StateName>, &StateValue)> {
        self.states.peek()
    }

    fn remove<SN>(&mut self, key: Side<SN>) -> Option<StateValue>
    where
        SN: Into<StateName>,
    {
        self.states
            .remove(&key.map(<SN as Into<StateName>>::into))
            .map(|item| item.1)
    }
}

/// The state name representation.
///
/// Instead of hardcoded values or enumerations it provides possibility to use
/// strings. They're flexible regardless to less control of correctness.
///
/// To avoid mutability on any level, uses [`Box<str>`].
#[derive(Debug, PartialEq, Eq, Hash, Clone, Deserialize, Display)]
#[serde(from = "String")]
#[display("{_0}")]
pub struct StateName(Box<str>);

impl From<&str> for StateName {
    fn from(value: &str) -> Self {
        Self(value.into())
    }
}

impl From<String> for StateName {
    fn from(value: String) -> Self {
        Self(value.into_boxed_str())
    }
}

impl StateName {
    /// Retrieves the state name of the king side castling.
    fn kingside_castling() -> Self {
        Self("kingside_castling".into())
    }

    /// Retrieves the state name of the queen side castling.
    fn queenside_castling() -> Self {
        Self("queenside_castling".into())
    }

    /// Retrieves the state name of the en passant target square.
    fn en_passant_target_square() -> Self {
        Self("en_passant_target_square".into())
    }

    /// Retrieves the state name of the en passant capture piece position.
    fn en_passant_capture_piece() -> Self {
        Self("en_passant_capture_piece".into())
    }
}

/// The state value representation.
///
/// Instead of hardcoded values or enumerations it provides possibility to use
/// strings. They're flexible regardless to less control of correctness.
///
/// To avoid mutability on any level, uses [`Box<str>`].
#[derive(Debug, PartialEq, Eq, Clone, Deserialize, Display)]
#[serde(from = "String")]
#[display("{{ value = {value}, lifetime = {lifetime} }}")]
pub struct StateValue {
    value: Box<str>,
    lifetime: StateLifetime,
}

impl StateValue {
    fn as_str(&self) -> &str {
        &self.value
    }
}

impl From<&str> for StateValue {
    fn from(value: &str) -> Self {
        Self {
            value: value.into(),
            lifetime: StateLifetime::Eternal,
        }
    }
}

impl From<String> for StateValue {
    fn from(value: String) -> Self {
        Self {
            value: value.into_boxed_str(),
            lifetime: StateLifetime::Eternal,
        }
    }
}

impl Ord for StateValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.lifetime.cmp(&other.lifetime)
    }
}

impl PartialOrd for StateValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Display)]
pub enum StateLifetime {
    Eternal,
    HalfmoveNumber(NonZeroU32),
}

impl Ord for StateLifetime {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let left = match self {
            StateLifetime::Eternal => u32::MAX,
            StateLifetime::HalfmoveNumber(number) => number.get(),
        };

        let right = match other {
            StateLifetime::Eternal => u32::MAX,
            StateLifetime::HalfmoveNumber(number) => number.get(),
        };

        right.cmp(&left)
    }
}

impl PartialOrd for StateLifetime {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Describes the state of a chess game.
///
/// Different states can change behavior of the game.
#[derive(PartialEq, Eq, Hash, Clone, Debug, Deserialize, Display)]
pub enum Side<T> {
    /// The state belongs to the white side.
    #[display("White({_0})")]
    White(T),

    /// The state belongs to the black side.
    #[display("Black({_0})")]
    Black(T),

    /// The state belongs to the white and the black sides.
    ///
    /// NOTE: it's not the same as using [Side::White] and [Side::Black] together.
    /// [Side::Both] means that a state is shared between wite and black sides.
    /// If one side consumes the state, an opposite side won't use this state anymore.
    #[display("Both({_0})")]
    Both(T),
}

impl<T> Side<T> {
    fn map<R>(self, f: impl FnOnce(T) -> R) -> Side<R> {
        match self {
            Side::White(t) => Side::White(f(t)),
            Side::Black(t) => Side::Black(f(t)),
            Side::Both(t) => Side::Both(f(t)),
        }
    }
}

/// The chess board representation.
///
/// Instead of manually modifying array the structrue provides high-level API
/// to modfy the chess board.
#[derive(Clone)]
struct ChessBoard {
    /// The one-dimensional array represents the whole board, divided by ranks (rows).
    ///
    /// To disambigue, the orientation is white. In other words, the top left cell is 'a8'
    /// the bottom right cell is 'h1'. And the orientation doesn't change over time, only
    /// visual representation flips while the original board remains as is.
    ///
    /// Board representation:
    ///
    /// '8' \[ 0] \[ 1] \[ 2] \[ 3] \[ 4] \[ 5] \[ 6] \[ 7]
    /// '7' \[ 8] \[ 9] \[10] \[11] \[12] \[13] \[14] \[15]
    /// '6' \[16] \[17] \[18] \[19] \[20] \[21] \[22] \[23]
    /// '5' \[24] \[25] \[26] \[27] \[28] \[29] \[30] \[31]
    /// '4' \[32] \[33] \[34] \[35] \[36] \[37] \[38] \[39]
    /// '3' \[40] \[41] \[42] \[43] \[44] \[45] \[46] \[47]
    /// '2' \[48] \[49] \[50] \[51] \[52] \[53] \[54] \[55]
    /// '1' \[56] \[57] \[58] \[59] \[60] \[61] \[62] \[63]
    ///  ---  'a'   'b'   'c'   'd'   'e'   'f'   'g'   'h'
    cells: [Square; 64],
}

impl ChessBoard {
    const CELLS_IN_ROW: usize = 8;

    /// Retrieves an actual index of board square by a conventional [BoardCell].
    fn get_index_by(board_cell: &BoardCell) -> usize {
        Self::CELLS_IN_ROW * board_cell.row.as_index() + board_cell.col.as_index()
    }

    fn squares(&self) -> impl Iterator<Item = (BoardCell, &Square)> {
        SquareIterator {
            index: 0,
            cells: &self.cells,
        }
    }
}

impl std::ops::Index<&BoardCell> for ChessBoard {
    type Output = Square;
    fn index(&self, index: &BoardCell) -> &Self::Output {
        &self.cells[Self::get_index_by(index)]
    }
}

impl std::ops::IndexMut<&BoardCell> for ChessBoard {
    fn index_mut(&mut self, index: &BoardCell) -> &mut Self::Output {
        &mut self.cells[Self::get_index_by(index)]
    }
}

struct SquareIterator<'a> {
    index: usize,
    cells: &'a [Square; 64],
}

impl<'a> Iterator for SquareIterator<'a> {
    type Item = (BoardCell, &'a Square);

    fn next(&mut self) -> Option<Self::Item> {
        if self.index == self.cells.len() {
            return None;
        }

        let row_index = self.index / ChessBoard::CELLS_IN_ROW;
        let col_index = self.index - ChessBoard::CELLS_IN_ROW * row_index;

        let row = Row::try_from((b'8' - row_index as u8) as char).expect("The row is invalid");
        let col =
            Column::try_from((b'a' + col_index as u8) as char).expect("The column is invalid");

        let iter_element = (BoardCell { col, row }, &self.cells[self.index]);

        self.index += 1;

        Some(iter_element)
    }
}

/// This enumeration represents the board square and answers, whether
/// the square is occupied or vacant.
///
/// Although it's possible to use with [`Option<T>`], but it's not the
/// chess's conventional way.
#[derive(Default, Debug, Clone)]
enum Square {
    #[default]
    Vacant,
    Occupied(ChessPiece),
}

impl Square {
    fn is_vacant(&self) -> bool {
        matches!(self, Square::Vacant)
    }

    fn is_occupied(&self) -> bool {
        matches!(self, Square::Occupied(_))
    }

    fn take(&mut self) -> Square {
        std::mem::replace(self, Square::Vacant)
    }
}

impl Default for ChessBoard {
    fn default() -> Self {
        Self {
            cells: [const { Square::Vacant }; 64],
        }
    }
}

impl From<&HashMap<BoardCell, ChessPiece>> for ChessBoard {
    fn from(table: &HashMap<BoardCell, ChessPiece>) -> Self {
        let mut board = Self::default();

        for (cell, piece) in table {
            board[cell] = Square::Occupied(piece.clone());
        }

        board
    }
}

#[derive(Clone, Default)]
pub struct OptimizedData {
    pub attack_squares: AttackSquares,
}

#[derive(Clone, Default)]
pub struct AttackSquares {
    white: HashSet<BoardCell>,
    black: HashSet<BoardCell>,
}

impl AttackSquares {
    fn clear(&mut self) {
        self.white.clear();
        self.black.clear();
    }

    fn extend<I>(&mut self, for_side: &ChessPieceColor, squares: I)
    where
        I: IntoIterator<Item = BoardCell>,
    {
        match for_side {
            ChessPieceColor::Black => self.black.extend(squares),
            ChessPieceColor::White => self.white.extend(squares),
        }
    }

    fn is_attacking(&self, piece_color: &ChessPieceColor, cell: &BoardCell) -> bool {
        match piece_color {
            ChessPieceColor::Black => self.white.contains(cell),
            ChessPieceColor::White => self.black.contains(cell),
        }
    }
}

#[derive(Clone)]
pub struct MoveInfo {
    pub changes: Changes,
}

/// The DAG (Directed Acyclic Graph) of changes in
/// the [`ChessGameEngine`].
///
/// Unlike [`pieces::Actions`], this graph stores
/// riches information about changes, and it's more
/// helful for the chess game engine to revert.
#[derive(Default, Clone)]
pub struct Changes {
    list: Vec<Change>,
    dependency_graph: DependencyGraph<NodeId>,
}

impl DirectedAcyclicGraph<NodeId, Change> for Changes {
    fn items(&self) -> &[Change] {
        &self.list
    }

    fn into_items(self) -> Vec<Change> {
        self.list
    }

    fn dependency_grap(&self) -> &DependencyGraph<NodeId> {
        &self.dependency_graph
    }
}

/// The change node.
///
/// Unlike [`pieces::Action`], it doesn't stores information
/// about relation, since it's hard to determine.
///
/// Instead the dependency graph is cloned with skipped nodes
/// and uses immutabely. Since the graph doesn't modifies over
/// time, it's the best way to store important information.
#[derive(Clone)]
pub struct Change {
    id: Option<NodeId>,
    kind: ChangeKind,
}

impl Get<NodeId> for Change {
    fn get(&self) -> Option<&NodeId> {
        self.id.as_ref()
    }
}

/// The effective change that has performed in the
/// [`ChessGameEngine`].
///
/// Despite having [`pieces::ActionKind`], this struct
/// is better for rich information and it's important
/// to revert any changes.
#[derive(Clone)]
pub enum ChangeKind {
    PieceMoved {
        from: BoardCell,
        to: BoardCell,
    },
    PieceRemoved {
        piece: ChessPiece,
        from: BoardCell,
    },
    PieceAdded {
        piece: ChessPiece,
        to: BoardCell,
    },
    #[allow(unused)]
    AddedState {
        state_key: Side<StateName>,
        // I doubt that the state value is needed, but
        // I'll leave it for an obscure case.
        state_value: StateValue,
    },
    RemovedState {
        state_key: Side<StateName>,
        state_value: StateValue,
    },
    #[allow(unused)]
    ReplacedState {
        state_key: Side<StateName>,
        old_state_value: StateValue,
        // I doubt that the state value is needed, but
        // I doubt that the state value is needed, but
        // I'll leave it for an obscure case.
        // I'll leave it for an obscure case.
        new_state_value: StateValue,
    },
}

fn cartesian_product<I, K, V>(maps: I) -> Vec<HashMap<K, V>>
where
    I: IntoIterator<Item = HashMap<K, V>>,
    K: Clone + Eq + std::hash::Hash,
    V: Clone,
{
    let mut result = vec![HashMap::new()];

    for map in maps.into_iter() {
        let mut next = Vec::new();

        for combination in &result {
            for (key, value) in &map {
                let mut new_combination = combination.clone();
                new_combination.insert(key.clone(), value.clone());
                next.push(new_combination);
            }
        }

        result = next;
    }

    result
}

#[cfg(test)]
mod test {
    use std::num::NonZeroU32;

    use crate::chess_core::{StateLifetime, StateValue};

    #[test]
    fn state_lifetime_ordering() {
        let first_state_value = StateValue {
            value: "hello".into(),
            lifetime: StateLifetime::Eternal,
        };

        let second_state_value = StateValue {
            value: "world".into(),
            lifetime: StateLifetime::HalfmoveNumber(NonZeroU32::new(28).unwrap()),
        };

        let third_state_value = StateValue {
            value: "!".into(),
            lifetime: StateLifetime::HalfmoveNumber(NonZeroU32::new(30).unwrap()),
        };

        assert_eq!(
            second_state_value.cmp(&third_state_value),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            third_state_value.cmp(&first_state_value),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            first_state_value.cmp(&second_state_value),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            first_state_value.cmp(&third_state_value),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            first_state_value.cmp(&first_state_value),
            std::cmp::Ordering::Equal
        );
    }
}
