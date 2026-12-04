use std::num::NonZeroU32;

use bevy::{
    asset::AssetLoader,
    ecs::system::SystemParam,
    platform::collections::{HashMap, HashSet},
    prelude::*,
};
use bevy_resvg::prelude::*;
use derive_more::{Display, From};
use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

use crate::{
    chess_core::{
        ChessGameEngine, Side, StateName,
        board::{BoardCell, Column, Row},
    },
    types::dag::{DependencyGraph, DependencyRelations, DirectedAcyclicGraph, Get, NodeId},
};

/// The plugin of a chess pieces.
///
/// It's separated from board since each chess piece can be so complicated,
/// and mixing them will end up an complicated situation.
///
/// This plugin introduces available chess pieces, providing information about,
/// appropriate assets and way to control visual information of pieces on the
/// board.
pub struct ChessPiecesPlugin;

impl Plugin for ChessPiecesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ChessPieceStorage>()
            .init_asset::<ChessPieceAsset>()
            .init_asset_loader::<ChessPieceAssetLoader>()
            .init_state::<PiecesResourceState>()
            .add_systems(Startup, load_pieces)
            .add_systems(
                Update,
                check_assets_loaded.run_if(in_state(PiecesResourceState::Loading)),
            );
    }
}

/// Pieces resource are loaded by [AssetServer] and they might be not ready immediately.
/// This state enumeration can help to call a method only at an appropriate moment, e.g.
/// after loading all assets.
#[derive(States, Debug, Default, PartialEq, Eq, Hash, Clone)]
pub enum PiecesResourceState {
    #[default]
    Loading,
    Ready,
}

/// Verifies whether all chess piece assets are loaded or not.
///
/// In success the resource availability state changes to [PiecesResourceState::Ready].
fn check_assets_loaded(
    mut state: ResMut<NextState<PiecesResourceState>>,
    piece_storage: Res<ChessPieceStorage>,
    asset_server: Res<AssetServer>,
) {
    if piece_storage.is_loaded_with_dependencies(&asset_server) {
        state.set(PiecesResourceState::Ready)
    }
}

/// Loads all available chess pieces from assets/pieces folder with.
pub fn load_pieces(mut storage: ResMut<ChessPieceStorage>, asset_server: Res<AssetServer>) {
    let piece_definitions = discover_piece_definitions().unwrap();

    for (piece_name, asset_path) in piece_definitions {
        storage
            .vocabulary
            .insert(ChessPieceName(piece_name), asset_server.load(asset_path));
    }
}

#[derive(SystemParam)]
pub struct ChessVocabulary<'w> {
    storage: Res<'w, ChessPieceStorage>,
    piece_assets: Res<'w, Assets<ChessPieceAsset>>,
}

impl<'w> ChessVocabulary<'w> {
    pub fn load_piece_asset(&'w self, piece_name: &ChessPieceName) -> Option<&'w ChessPieceAsset> {
        self.storage
            .load_piece_asset(piece_name, &self.piece_assets)
    }
}

/// The storage of all available chess piece assets.
///
/// Used for requesting a chess piece asset to recieve definition and images.
#[derive(Resource, Default)]
pub struct ChessPieceStorage {
    vocabulary: HashMap<ChessPieceName, Handle<ChessPieceAsset>>,
}

impl ChessPieceStorage {
    pub fn is_loaded_with_dependencies(&self, asset_server: &AssetServer) -> bool {
        self.vocabulary
            .values()
            .all(|handle| asset_server.is_loaded_with_dependencies(handle))
    }

    pub fn load_piece_asset<'a>(
        &self,
        piece_name: &ChessPieceName,
        assets: &'a Assets<ChessPieceAsset>,
    ) -> Option<&'a ChessPieceAsset> {
        self.vocabulary
            .get(piece_name)
            .and_then(move |handle| assets.get(handle))
    }
}

/// An unique chess piece name, used as key to a specific chess piece asset if available.
#[derive(Debug, PartialEq, Eq, Hash, Clone, Deserialize, From, Display)]
#[from(String)]
#[serde(from = "String")]
pub struct ChessPieceName(pub String);

/// A short chess piece description, used only for rendering.
#[derive(Component, Debug, Clone, Deserialize)]
pub struct ChessPiece {
    pub name: ChessPieceName,
    pub color: ChessPieceColor,
}

/// The color of chess piece, defining the side.
#[derive(Debug, Default, Clone, Deserialize, Display, PartialEq)]
pub enum ChessPieceColor {
    #[display("black")]
    Black,

    #[default]
    #[display("white")]
    White,
}

impl ChessPieceColor {
    pub fn is_ally(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Black, Self::Black) | (Self::White, Self::White)
        )
    }

    pub fn opposite(&self) -> Self {
        match self {
            ChessPieceColor::Black => ChessPieceColor::White,
            ChessPieceColor::White => ChessPieceColor::Black,
        }
    }
}

/// A chess piece asset, containing all important information about it:
///
///  - the description of the chess piece;
///  - images of the chess piece.
///
/// Used as source of truth about information of a piece.
#[derive(Asset, TypePath, Debug)]
pub struct ChessPieceAsset {
    pub definition: ChessPieceDefinition,
    pub images: ChessPieceImageAssets,
}

/// The definition of a chess piece, containing all information about it.
///
/// Used to define available legal moves, captures, special moves and other
/// kind of information.
///
/// It deserialized from `pieces/{short_piece_name}/definition.ron`
#[derive(Debug, Deserialize)]
pub struct ChessPieceDefinition {
    /// The short name of the chess piece, usually an unique name.
    pub short_name: String,

    /// The full name of the chess piece to display to a user.
    pub full_name: String,

    /// Is this piece very important or not.
    ///
    /// VIP — very important piece.
    pub is_vip: bool,

    /// The action list that should be triggered when a piece has removed
    /// from the board.
    pub on_removed: Actions,

    /// The list of movement rules of the chess pieces.
    pub movement_rules: Vec<MovementRule>,

    /// The images of a chess piece, used to display on screen.
    images: ChessPieceImages,
}

/// The definition of moves for the chess piece.
///
/// Instead of thinking about "just moving" better to think
/// about it as "generate candidate squares to which the move
/// can be performed". Only in this case the move rules are
/// absurdly simple.
///
/// In result there are should be available candidate squares
/// that'll be used in next stage of finding legal, attacking
/// and other kind of squares.
#[derive(Debug, Deserialize)]
pub struct MovementRule {
    /// The type of movement rule.
    ///
    /// It helps distinguish different movement rules and process
    /// the chess game engine evaluation correctly.
    pub move_type: MovementType,

    /// The conditions of the candidate square to which the move
    /// might be performed.
    pub conditions: Vec<Condition>,

    /// The list of required requests that is needed to be performed
    /// before any move and actions.
    pub requests: Vec<Request>,

    /// The list of move square generators.
    pub generators: Vec<MoveGenerator>,

    /// The definition on what should the piece behave when it met
    /// an obstruction on a generation way.
    pub on_obstruction: ObstructionBehavior,

    /// The list of actions that must be performed.
    pub actions: Actions,
}

impl MovementRule {
    /// Generates all [`CandidateSquare`]s from the origin cell and with the picked
    /// chess piece.
    ///
    /// The movement rules are enforced, therefore the [`MovementRule`] should be
    /// properly defined if you want to have predictable behavior.
    ///
    /// The current implementation is "first-fail", in other words a current generator
    /// stops further generation and uses a next one.
    pub fn generate_candidate_moves(
        &self,
        origin_cell: &BoardCell,
        piece: &ChessPiece,
        chess_game_engine: &ChessGameEngine,
    ) -> Vec<CandidateMove> {
        let mut candidates = Vec::new();

        for generator in &self.generators {
            candidates.extend(self.generate_candidate_squares(
                origin_cell,
                piece,
                chess_game_engine,
                generator,
                MoveGenerationType::CandidateMoves,
            ));
        }

        candidates
    }

    pub fn generate_attack_squares(
        &self,
        origin_cell: &BoardCell,
        piece: &ChessPiece,
        chess_game_engine: &ChessGameEngine,
    ) -> HashSet<BoardCell> {
        let mut attack_squares = HashSet::new();

        match self.move_type {
            MovementType::JustMove | MovementType::Special => (),
            MovementType::Attack => attack_squares.extend(
                self.generators
                    .iter()
                    .flat_map(|generator| {
                        self.generate_candidate_squares(
                            origin_cell,
                            piece,
                            chess_game_engine,
                            generator,
                            MoveGenerationType::AttackSquares,
                        )
                    })
                    .map(|candidate| candidate.target_square),
            ),
        }

        attack_squares
    }

    fn generate_candidate_squares(
        &self,
        origin_cell: &BoardCell,
        piece: &ChessPiece,
        chess_game_engine: &ChessGameEngine,
        generator: &MoveGenerator,
        generation_type: MoveGenerationType,
    ) -> Vec<CandidateMove> {
        let mut candidates = vec![];

        'square_generation: for square in generator.start_from(origin_cell.clone()) {
            let all_conditions_met = self.conditions.iter().all(|condition| {
                condition.is_met(
                    ConditionCheckContext {
                        origin_cell,
                        target_cell: &square,
                        piece,
                        generation_type: Some(&generation_type),
                    },
                    chess_game_engine,
                )
            });

            // INFO: First fail, stop further generation.
            if !all_conditions_met {
                break;
            }

            let target_square = &chess_game_engine.board[&square];

            let candidate_square = CandidateMove {
                target_square: square,
                requests: self.requests.clone(),
                actions: self.actions.clone(),
            };

            let on_obstruction_action = match target_square {
                super::Square::Vacant => &self.on_obstruction.on_empty,
                super::Square::Occupied(other_piece) => {
                    if piece.color.is_ally(&other_piece.color) {
                        &self.on_obstruction.on_ally
                    } else {
                        &self.on_obstruction.on_enemy
                    }
                }
            };

            let mut to_stop = false;
            match on_obstruction_action {
                ObstructionAction::Discard => {
                    break 'square_generation;
                }
                ObstructionAction::Stop => to_stop = true,
                ObstructionAction::Continue => (),
            }

            candidates.push(candidate_square);

            if to_stop {
                break;
            }
        }

        candidates
    }
}

#[derive(Debug, Clone)]
pub struct CandidateMove {
    pub target_square: BoardCell,
    pub requests: Vec<Request>,
    pub actions: Actions,
}

#[derive(Debug, Deserialize, Clone)]
pub enum MovementType {
    JustMove,
    Special,
    Attack,
}

/// The definition of a move condition.
///
/// Some of moves can be performed only after if their conditions are met.
/// Otherwise the move will be discarded and won't be used at current moment.
#[derive(Debug, Deserialize, Clone)]
pub enum Condition {
    /// Verifies whether the value is true.
    ///
    /// There are different ways to verify the value:
    ///
    ///  - If the value is the state, then it verifies the existence
    ///    of the state and checks is the value equal `true`.
    ///  - If the value is arbitrary, the verification is based purely
    ///    on logic, and the result might be not expeted. If you're not
    ///    sure, then use [`Condition::Equal`] variant which have
    ///    more predictable result.
    IsTrue(Value),

    /// Verifies is the both provided values are equal.
    ///
    /// To verify the values, all of them converts into a string and
    /// checks is both of strings are equal or not.
    ///
    /// To avoid ambiguity, these strings may have their tag. For instance,
    /// the [`Value::Row`] will have tag "row" before the value (i.e. "row:e").
    Equal(Value, Value),

    /// Checks whether the underlying value is empty or not.
    ///
    /// It uses logical evaluation instead of converting everything into strings.
    IsEmpty(Value),

    /// Negates the inner condition.
    Not(Box<Condition>),

    /// Returns true if one of conditions is true.
    Or(Box<Condition>, Box<Condition>),

    /// Returns true if the square under an attack.
    IsUnderAttack(Value),

    /// Ignores when a move generator tries to generate attack squares.
    IgnoreAtAttackGeneration(Box<Condition>),
}

impl Condition {
    pub fn is_met(
        &self,
        condition_check_context: ConditionCheckContext,
        chess_game_engine: &ChessGameEngine,
    ) -> bool {
        match self {
            Condition::IsTrue(value) => match value {
                Value::State(state_key) => chess_game_engine
                    .states
                    .get(state_key.clone())
                    .is_some_and(|value| value.as_str() == "true"),

                // INFO: not supported.
                Value::Row(_)
                | Value::Column(_)
                | Value::Square(_)
                | Value::OriginRow
                | Value::TargetRow
                | Value::OriginColumn
                | Value::TargetColumn
                | Value::SelfColor
                | Value::Color(_)
                | Value::ChessPiece(_)
                | Value::FromRequest(_) => false,
            },
            Condition::Equal(lhs, rhs) => {
                lhs.encode_to_string(condition_check_context.clone(), chess_game_engine)
                    == rhs.encode_to_string(condition_check_context, chess_game_engine)
            }
            Condition::IsEmpty(value) => match value {
                Value::State(state_key) => {
                    chess_game_engine.states.get(state_key.clone()).is_none()
                }
                Value::Square(square) => match square {
                    Square::Origin => {
                        chess_game_engine.board[condition_check_context.origin_cell].is_vacant()
                    }
                    Square::Target => {
                        chess_game_engine.board[condition_check_context.target_cell].is_vacant()
                    }
                    Square::Explicit(board_cell) => chess_game_engine.board[board_cell].is_vacant(),
                    Square::OffsetFromOrigin(vector) => {
                        let Some(target) = condition_check_context.origin_cell.clone() + vector
                        else {
                            return false;
                        };

                        chess_game_engine.board[&target].is_vacant()
                    }
                },

                // INFO: not supported at current moment.
                Value::SelfColor
                | Value::Color(_)
                | Value::OriginColumn
                | Value::TargetColumn
                | Value::OriginRow
                | Value::TargetRow
                | Value::Row(_)
                | Value::Column(_)
                | Value::ChessPiece(_)
                | Value::FromRequest(_) => false,
            },
            Condition::Not(move_condition) => {
                !move_condition.is_met(condition_check_context, chess_game_engine)
            }
            Condition::Or(lhs, rhs) => {
                lhs.is_met(condition_check_context.clone(), chess_game_engine)
                    || rhs.is_met(condition_check_context, chess_game_engine)
            }
            Condition::IsUnderAttack(value) => match value {
                Value::State(state_key) => {
                    let Some(cell) = chess_game_engine
                        .states
                        .get(state_key.clone())
                        .and_then(|state_value| Square::decode_from_string(&state_value.value))
                        .and_then(|square| square.get_cell(&condition_check_context))
                    else {
                        return false;
                    };

                    chess_game_engine
                        .optimized_data
                        .attack_squares
                        .is_attacking(&condition_check_context.piece.color, &cell)
                }
                Value::Square(square) => {
                    let Some(cell) = square.get_cell(&condition_check_context) else {
                        return false;
                    };

                    chess_game_engine
                        .optimized_data
                        .attack_squares
                        .is_attacking(&condition_check_context.piece.color, &cell)
                }

                // INFO: not supported.
                Value::Row(_)
                | Value::Column(_)
                | Value::OriginRow
                | Value::TargetRow
                | Value::OriginColumn
                | Value::TargetColumn
                | Value::SelfColor
                | Value::Color(_)
                | Value::ChessPiece(_)
                | Value::FromRequest(_) => false,
            },
            Condition::IgnoreAtAttackGeneration(condition) => {
                condition_check_context
                    .generation_type
                    .is_some_and(MoveGenerationType::is_attack_squares)
                    || condition.is_met(condition_check_context, chess_game_engine)
            }
        }
    }
}

#[derive(Clone)]
pub struct ConditionCheckContext<'a> {
    pub origin_cell: &'a BoardCell,
    pub target_cell: &'a BoardCell,
    pub piece: &'a ChessPiece,
    pub generation_type: Option<&'a MoveGenerationType>,
}

/// The request is the process of asking a user/player to make a decision
/// among possible options that a movement rules can provide.
///
/// It has to be proceed before any move and performing the actoins, because
/// these actions can be related to the request. If one of actions in the list
/// has relation to the request, but it's absent from the movement rule, then
/// it's a declaration mistake.
///
/// The request has to be implemented with a finite (importantly small) amount
/// of possible outcomes. Otherwise the chess game engine, and furthermore the
/// AI evaluation will not quickly perform possible operations.
#[derive(Debug, Deserialize, Clone)]
pub struct Request {
    /// The name of the request.
    ///
    /// Uses as reference for an action.
    pub name: Box<str>,

    /// The kind of the request.
    pub kind: RequestKind,
}

/// This type contains possible requests capabilities for the chess piece
/// description.
#[derive(Debug, Deserialize, Clone)]
pub enum RequestKind {
    /// Requests a user/player to select a piece from the list.
    SelectPiece {
        #[serde(deserialize_with = "variant_deserializer")]
        variants: Vec<Value>,
    },
}

fn variant_deserializer<'de, D>(deserializer: D) -> Result<Vec<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    let values = <Vec<Value>>::deserialize(deserializer)?;

    for value in &values {
        if !matches!(value, Value::ChessPiece(_)) {
            return Err(serde::de::Error::custom("Expected a chess piece."));
        }
    }

    Ok(values)
}

#[derive(Clone)]
pub enum MoveGenerationType {
    CandidateMoves,
    AttackSquares,
}

impl MoveGenerationType {
    fn is_attack_squares(&self) -> bool {
        matches!(self, MoveGenerationType::AttackSquares)
    }
}

/// The move generator generates candidate squares.
#[derive(Debug, Deserialize)]
pub enum MoveGenerator {
    Vector {
        /// The vector that defines a destination from a current square.
        direction: Vector,

        /// The distance tells how long the vector can be.
        ///
        /// It's basically vector multiplication: $direction \cdot distance$
        max_distance: MoveDistance,
    },
}

#[derive(Debug, Deserialize, Clone)]
pub enum MoveDistance {
    /// The finite amount of a distance.
    Times(NonZeroU32),

    /// The infinite amount of a distance.
    Infinite,
}

impl MoveGenerator {
    pub fn start_from(&self, origin: BoardCell) -> impl Iterator<Item = BoardCell> {
        match self {
            MoveGenerator::Vector {
                direction,
                max_distance,
            } => VectorGenerator {
                origin,
                distance: 1,
                direction: *direction,
                max_distance: max_distance.clone(),
            },
        }
    }
}

pub struct VectorGenerator {
    origin: BoardCell,
    direction: Vector,
    distance: u32,
    max_distance: MoveDistance,
}

impl Iterator for VectorGenerator {
    type Item = BoardCell;

    fn next(&mut self) -> Option<Self::Item> {
        match &self.max_distance {
            MoveDistance::Times(count) => {
                if self.distance > count.get() {
                    return None;
                }
            }
            MoveDistance::Infinite => (),
        }

        let vector = self.direction * self.distance;
        let mut destination = self.origin.clone();
        destination.row = (destination.row + vector.y())?;
        destination.col = (destination.col + vector.x())?;

        self.distance += 1;

        Some(destination)
    }
}

/// The value is the generic type that collect all available types
/// for checking and using value. Without it the declarative way
/// of moving pieces cannot be implemented.
///
/// There's a big complexity to perform specific operations. For instance,
/// a try to verify [`Condition::IsTrue`] might not be success for any
/// value type. Therefore the verification is under explicit control and
/// can be performed for available types, even if all types are combined
/// in [Value] enumeration, though.
#[derive(Debug, Deserialize, Clone)]
pub enum Value {
    /// The state itself is the value.
    ///
    /// It also means that it can be verified either by its name or its value,
    /// depending on the context.
    State(Side<StateName>),

    /// The secific defined row itself is the value.
    ///
    /// **NOTE:** Cannot be stored in a state.
    Row(Row),

    /// The secific defined column itself is the value.
    ///
    /// **NOTE:** Cannot be stored in a state.
    Column(Column),

    /// The secific defined square itself is the value.
    ///
    /// **NOTE:** Can be stored in a state.
    Square(Square),

    /// The row on which the piece is placed before any move itself is the value.
    ///
    /// **NOTE:** Cannot be stored in a state.
    OriginRow,

    /// The row on which the piece is placed after any move itself is the value.
    ///
    /// **NOTE:** Cannot be stored in a state.
    TargetRow,

    /// The column on which the piece is placed before any move itself is the value.
    ///
    /// **NOTE:** Cannot be stored in a state.
    OriginColumn,

    /// The column on which the piece is placed after any move itself is the value.
    ///
    /// **NOTE:** Cannot be stored in a state.
    TargetColumn,

    /// The piece self color itself is the value.
    ///
    /// Usually this variant uses for verifying the current color of the chess piece.
    SelfColor,

    /// The piece color itself is the value.
    ///
    /// It helps to determine on which side the piece.
    Color(ChessPieceColor),

    /// The chess piece.
    ///
    /// Usually uses to put on the board. Can be defined explicitly or get by
    /// [`Value::FromRequest`].
    ChessPiece(ChessPiece),

    /// The value that has get from requests.
    ///
    /// The definition cannot know the actual value and the chess game engine
    /// resolves the actual value.
    FromRequest(Box<str>),
}

impl Value {
    pub fn encode_to_string(
        &self,
        condition_check_context: ConditionCheckContext,
        chess_game_engine: &ChessGameEngine,
    ) -> String {
        match self {
            Value::State(state_key) => chess_game_engine
                .states
                .get(state_key.clone())
                .map(|state_value| state_value.as_str().to_owned())
                .unwrap_or_default(),
            Value::Row(row) => format!("row:{row}"),
            Value::OriginRow => format!("row:{}", condition_check_context.origin_cell.row),
            Value::TargetRow => format!("row:{}", condition_check_context.target_cell.row),
            Value::Column(column) => format!("column:{column}"),
            Value::OriginColumn => format!("column:{}", condition_check_context.origin_cell.col),
            Value::TargetColumn => format!("column:{}", condition_check_context.target_cell.col),
            Value::Square(square) => {
                square.encode_to_string(condition_check_context, chess_game_engine)
            }
            Value::SelfColor => format!("color:{}", condition_check_context.piece.color),
            Value::Color(chess_piece_color) => format!("color:{chess_piece_color}"),
            Value::ChessPiece(chess_piece) => {
                format!("piece:{};color:{}", chess_piece.name, chess_piece.color)
            }
            Value::FromRequest(request_name) => format!("request_name:{request_name}"),
        }
    }
}

/// The information about square.
///
/// It can be converted into [BoardCell] to store in a state.
#[derive(Debug, Deserialize, Clone)]
pub enum Square {
    /// Uses the square where a piece is placed before any move.
    Origin,
    /// Uses the square where a piece is placed after any move.
    Target,
    /// Uses an explicitly defined square.
    Explicit(BoardCell),
    /// Uses the square that is placed somewhere from origin by [`Vector`].
    OffsetFromOrigin(Vector),
}

impl Square {
    fn get_cell(&self, condition_check_context: &ConditionCheckContext) -> Option<BoardCell> {
        Some(match self {
            Square::Origin => condition_check_context.origin_cell.clone(),
            Square::Target => condition_check_context.target_cell.clone(),
            Square::Explicit(board_cell) => board_cell.clone(),
            Square::OffsetFromOrigin(vector) => {
                (condition_check_context.origin_cell.clone() + vector)?
            }
        })
    }

    fn encode_to_string(
        &self,
        condition_check_context: ConditionCheckContext,
        _chess_game_engine: &ChessGameEngine,
    ) -> String {
        match self {
            Square::Origin => format!("square:{}", condition_check_context.origin_cell),
            Square::Target => format!("square:{}", condition_check_context.target_cell),
            Square::Explicit(board_cell) => format!("square:{board_cell}"),
            Square::OffsetFromOrigin(vector) => {
                let mut destination_square = condition_check_context.origin_cell.clone();

                let Some(row) = destination_square.row + vector.y() else {
                    return String::default();
                };

                let Some(col) = destination_square.col + vector.x() else {
                    return String::default();
                };

                destination_square.row = row;
                destination_square.col = col;

                format!("square:{destination_square}")
            }
        }
    }

    pub fn decode_from_string(input: &str) -> Option<Self> {
        if !input.starts_with("square:") {
            return None;
        }

        let cell = input.trim_start_matches("square:");
        if !cell.is_ascii() && cell.len() != 2 {
            return None;
        }

        Some(Square::Explicit(BoardCell::try_from(cell).ok()?))
    }
}

#[derive(Debug, Deserialize)]
pub struct ObstructionBehavior {
    pub on_ally: ObstructionAction,
    pub on_enemy: ObstructionAction,
    pub on_empty: ObstructionAction,
}

#[derive(Debug, Deserialize)]
pub enum ObstructionAction {
    Discard,
    Stop,
    Continue,
}

/// The DAG (Directed Acyclic Graph) of actions that
/// should be performed in the [`ChessGameEngine`].
#[derive(Debug, Clone)]
pub struct Actions {
    /// The list of actions from descrition file.
    ///
    /// Don't iterate over these values, instead use
    /// topological traverse to preserve the order
    /// of actions.
    list: Vec<Action>,

    /// The dependency graph that actually helps to
    /// make the order among actions.
    ///
    /// Note that the dependency graph doesn't enforces
    /// execution of action, it just presrves the order.
    dependency_graph: DependencyGraph<NodeId>,
}

/// The type defines the action that can be performed in the
/// chess game engine ([`ChessGameEngine`]).
///
/// Usually, the action is effective. In other words, if it
/// cannot be performed, then it can be skipped in favor on
/// other actions.
///
/// For instance, the action removes a state that doesn't exist
/// in the [`ChessGameEngine`], then it doesn't performed and
/// skipped.
///
/// The order of actions is unknown until explicitly set `before`
/// or `after`.
#[derive(Debug, Deserialize, Clone)]
pub struct Action {
    /// The identifier of action that should be referred to.
    #[serde(default)]
    pub id: Option<NodeId>,

    pub kind: ActionKind,

    /// The action should be performed before named ones in the
    /// list.
    ///
    /// To use this field, the [`Action::id`] should be set!
    #[serde(default)]
    before: HashSet<NodeId>,

    /// The action should be performed after named ones in the
    /// list.
    ///
    /// To use this field, the [`Action::id`] should be set!
    #[serde(default)]
    after: HashSet<NodeId>,
}

impl Get<NodeId> for Action {
    fn get(&self) -> Option<&NodeId> {
        self.id.as_ref()
    }
}

impl DependencyRelations<NodeId> for Action {
    fn depends_on(&self) -> &HashSet<NodeId> {
        &self.after
    }

    fn dependents(&self) -> &HashSet<NodeId> {
        &self.before
    }
}

/// An action that can be performed in the chess engine.
#[derive(Debug, Deserialize, Clone)]
pub enum ActionKind {
    /// Move the piece itself to a selected destination square.
    MoveSelf,

    /// Move a piece form one square to another.
    ///
    /// It also affects any other pieces.
    Move {
        from: BoardCell,
        to: BoardCell,
    },

    /// Removes a piece from a specific position.
    RemovePiece(Position),

    /// Adds a piece to a specific position.
    AddPiece {
        to: Position,
        piece: Value,
    },

    /// Remove the state.
    RemoveState(Side<StateName>),

    /// Remove the state only and only if these conditions are met.
    RemoveStateIf {
        name: Side<StateName>,
        conditions: Vec<Condition>,
    },

    /// Add a state.
    AddState {
        name: Side<StateName>,
        value: Value,
        lifetime: StateLifetimeDeclaration,
    },
}

/// The type groups effective information about position
/// on the board.
///
/// It's helpful for piece positions (relative and absolute).
/// Also it allows to get a position from a state, if it has
/// correctly endcoded.
#[derive(Debug, Deserialize, Clone)]
pub enum Position {
    Square(Square),
    State(Side<StateName>),
}

#[derive(Debug, Deserialize, Clone)]
pub enum StateLifetimeDeclaration {
    Eternal,
    Halfmoves(NonZeroU32),
}

impl<'de> Deserialize<'de> for Actions {
    fn deserialize<D>(deserializer: D) -> std::prelude::v1::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let action_list = <Vec<Action>>::deserialize(deserializer)?;

        let dependency_graph = match DependencyGraph::try_from(&*action_list) {
            Ok(graph) => graph,
            Err(err) => return Err(serde::de::Error::custom(err.to_string())),
        };

        Ok(Actions {
            list: action_list,
            dependency_graph,
        })
    }
}

impl DirectedAcyclicGraph<NodeId, Action> for Actions {
    fn items(&self) -> &[Action] {
        &self.list
    }

    fn into_items(self) -> Vec<Action> {
        self.list
    }

    fn dependency_grap(&self) -> &DependencyGraph<NodeId> {
        &self.dependency_graph
    }
}

/// The 2D vector.
///
/// To visualize it, better see the diagram below:
/// ```
///        (0, -1)
///           ^
///           |
/// (-1, 0) <-O-> (1, 0)
///           |
///           v
///        (0, 1)
/// ```
///
/// The board squares count from the top-left corner, and
/// the vector represents in (X, Y) offset form a current square.
///
/// If:
/// - The X coordinate is positive, it moves right in X count.
/// - The X coordinate is negative, it moves left in X count.
/// - The Y coordinate is positive, it moves below in Y count.
/// - The Y coordinate is negative, it moves above in Y count.
///
/// Also it means that a move can pass through any other pieces,
/// i.e. "jumps over them", like the knight.
#[derive(Debug, Deserialize, Clone, Copy, Display)]
#[serde(from = "[i32; 2]")]
#[display("({}, {})", _0[0], _0[1])]
pub struct Vector([i32; 2]);

impl Vector {
    /// The X_1 (X) component of the 2D vector.
    pub fn x(&self) -> i32 {
        self.0[0]
    }

    /// The X_2 (Y) component of the 2D vector.
    pub fn y(&self) -> i32 {
        self.0[1]
    }
}

impl From<[i32; 2]> for Vector {
    fn from(value: [i32; 2]) -> Self {
        Self(value)
    }
}

impl std::ops::Mul<u32> for Vector {
    type Output = Self;

    fn mul(mut self, rhs: u32) -> Self::Output {
        self.0[0] = self.0[0].saturating_mul(rhs as i32);
        self.0[1] = self.0[1].saturating_mul(rhs as i32);
        self
    }
}

/// The chess piece image paths as strings.
///
/// Usually used local (resolved) path to an image instead of a path from the asset folder.
/// In other words, the `white_king.svg` path will be resolved as
/// `pieces/{short_piece_name}/white_king.svg`.
#[derive(Debug, Deserialize, Serialize)]
struct ChessPieceImages {
    white: String,
    black: String,
}

/// The loaded images of the chess piece.
///
/// Used only to display on screen.
#[derive(Debug)]
pub struct ChessPieceImageAssets {
    pub white: Handle<SvgAsset>,
    pub black: Handle<SvgAsset>,
}

impl ChessPieceImageAssets {
    pub fn resolve_color(&self, chess_piece_color: &ChessPieceColor) -> Handle<SvgAsset> {
        match chess_piece_color {
            ChessPieceColor::White => self.white.clone(),
            ChessPieceColor::Black => self.black.clone(),
        }
    }
}

/// Loads a chess piece information from a given path.
///
/// The requirements:
///
///  - Piece information should be placed at `pieces/{short_piece_name}`
///  - The `pieces/{short_piece_name}` contains 3 files:
///     - `definition.ron`
///     - An image of white variant
///     - An image of black variant
///  - The `definition.ron` reads as [ChessPieceDefinition]
///  - The images are in SVG formats.
///
/// If requirements are met, then a chess piece asset will be loaded without any issues.
#[derive(Default, TypePath)]
struct ChessPieceAssetLoader;

#[derive(Debug, Error)]
enum ChessPieceAssetLoaderError {
    #[error("Could not load an asset: {0}")]
    Io(#[from] std::io::Error),

    #[error("Could not parse a path of an asset: {0}")]
    ParseAssetPath(#[from] bevy::asset::ParseAssetPathError),

    #[error("Could not parse RON: {0}")]
    RonSpannedError(#[from] ron::error::SpannedError),
}

impl AssetLoader for ChessPieceAssetLoader {
    type Asset = ChessPieceAsset;
    type Settings = ();
    type Error = ChessPieceAssetLoaderError;

    fn load(
        &self,
        reader: &mut dyn bevy::asset::io::Reader,
        _settings: &Self::Settings,
        load_context: &mut bevy::asset::LoadContext,
    ) -> impl bevy::tasks::ConditionalSendFuture<
        Output = std::prelude::v1::Result<Self::Asset, Self::Error>,
    > {
        async {
            let mut buffer = Vec::new();
            reader.read_to_end(&mut buffer).await?;
            let definition = ron::de::from_bytes::<ChessPieceDefinition>(&buffer)?;

            Ok(ChessPieceAsset {
                images: ChessPieceImageAssets {
                    white: load_context.load(
                        load_context
                            .path()
                            .resolve_embed_str(&definition.images.white)?,
                    ),
                    black: load_context.load(
                        load_context
                            .path()
                            .resolve_embed_str(&definition.images.black)?,
                    ),
                },
                definition,
            })
        }
    }
}

/// Discovers all available chess pieces in `assets/pieces`.
///
/// At current moment it just uses the `short_piece_name` from
/// `assets/pieces/{short_piece_name}/definition.ron` as unique name of a chess piece.
///
/// Since `AssetServer` cannot easily load immediately a chess piece definition,
/// and the code need to know what is the short name of a chess piece. So it's just an
/// convention.
fn discover_piece_definitions() -> std::io::Result<Vec<(String, String)>> {
    let mut definitions = Vec::new();

    for entry in std::fs::read_dir("assets/pieces")? {
        let entry = entry?;
        let file_type = entry.file_type()?;

        if !file_type.is_dir() {
            continue;
        }

        let definition = entry.path().join("definition.ron");

        if !definition.is_file() {
            continue;
        }

        let Some(piece_name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };

        definitions.push((
            piece_name.clone(),
            format!("pieces/{piece_name}/definition.ron"),
        ));
    }

    definitions.sort();

    Ok(definitions)
}
