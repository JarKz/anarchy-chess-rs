use bevy::{
    asset::RenderAssetUsages,
    color::palettes::css::{GREEN, RED, WHITE},
    ecs::{query::QueryData, system::SystemParam},
    mesh::{Indices, PrimitiveTopology},
    platform::collections::HashMap,
    prelude::*,
    render::render_resource::AsBindGroup,
    sprite_render::{Material2d, Material2dPlugin},
};
use bevy_resvg::vector::asset::SvgAsset;

use crate::{
    animation_functions::{EaseInCubic, EaseOutSine},
    chess_core::{
        BOARD_MARKS_Z, BoardAndPieces, BoardEntities, BoardInputState, ChessGameEngine,
        ChessPieceBundle, DRAGGING_PIECE_Z, HIGHLIGHT_ARROW_Z, MoveProcessingContext,
        OUTLINE_MARK_Z, PIECE_Z, ProcessMoves, REQUEST_UI_Z, Square,
        board::{AsIndex, BoardCell, BoardGeometry, CellPosition},
        pieces::{self, CandidateMove, ChessPiece, ChessVocabulary, Value},
    },
};

pub struct PointerInteractionPlugin;

impl Plugin for PointerInteractionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PointerInteraction>()
            .init_resource::<HoverCell>()
            .init_resource::<HighlightStorage>()
            .add_plugins(Material2dPlugin::<RippleMaterial>::default())
            .add_systems(
                Startup,
                (
                    initialize_materials,
                    initialize_outline_marker,
                    initialize_board_highlights,
                    initialize_ripple_resources,
                )
                    .chain(),
            )
            .add_systems(
                Update,
                (
                    (
                        resize_outline_marker,
                        resize_action_marks,
                        resize_user_highlights,
                        resize_ripples,
                    )
                        .run_if(resource_changed::<BoardGeometry>),
                    action_mark_appearance,
                    animate_ripples,
                    animate_hovered_select_piece_option,
                ),
            )
            .add_systems(PostUpdate, (handle_mouse_interaction, move_dragging_piece))
            .add_observer(outline_square_on_hover)
            .add_observer(on_piece_drag.run_if(in_state(BoardInputState::AwaitingInput)))
            .add_observer(spawn_action_marks)
            .add_observer(despawn_action_marks)
            .add_observer(on_piece_release)
            .add_observer(process_piece_move)
            .add_observer(return_dragging_piece)
            .add_observer(return_piece)
            .add_observer(trigger_ripple_effect)
            .add_observer(register_highlight_start_cell)
            .add_observer(make_highlight)
            .add_observer(remove_user_hihglights)
            .add_observer(show_request)
            .add_observer(on_select_piece_in_request_window)
            .add_observer(hover_select_piece_option);
    }
}

#[derive(Resource)]
struct InteractionMaterials {
    action_circle: Handle<Mesh>,
    action_ring: Handle<Mesh>,
    action_color: Handle<ColorMaterial>,

    outline_square: Handle<Mesh>,
    outline_color: Handle<ColorMaterial>,
}

pub fn initialize_materials(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    commands.insert_resource(InteractionMaterials {
        action_circle: meshes.add(Circle::new(0.5)),
        action_ring: meshes.add(Circle::new(0.5).to_ring(0.08)),
        action_color: materials.add(Color::srgba(0.5, 0.5, 0.5, 0.6)),

        outline_square: meshes.add(Rectangle::new(1.0, 1.0).to_ring(0.04)),
        outline_color: materials.add(Color::WHITE),
    })
}

#[derive(Component)]
pub struct CellOutlineMarker;

fn initialize_outline_marker(
    mut commands: Commands,
    interaction_materials: Res<InteractionMaterials>,
) {
    commands.spawn((
        CellOutlineMarker,
        Mesh2d(interaction_materials.outline_square.clone()),
        MeshMaterial2d(interaction_materials.outline_color.clone()),
        Transform::from_xyz(0.0, 0.0, OUTLINE_MARK_Z),
        Visibility::Hidden,
    ));
}

fn resize_outline_marker(
    board_geometry: Res<BoardGeometry>,
    hover_cell: Res<HoverCell>,
    mut outline_marker: Single<&mut Transform, With<CellOutlineMarker>>,
) {
    let Some(cell) = &hover_cell.cell else {
        return;
    };

    outline_marker.translation = board_geometry
        .cell_position(cell)
        .extend(outline_marker.translation.z);
    outline_marker.scale = Vec3::splat(board_geometry.cell_size());
}

#[derive(SystemParam)]
pub struct Input<'w, 's> {
    pub buttons: Res<'w, ButtonInput<MouseButton>>,
    pub window: Single<'w, 's, &'static Window>,
    pub camera: Single<'w, 's, (&'static Camera, &'static GlobalTransform)>,
}

#[derive(Event)]
struct LmbPressed {
    position: Vec2,
}

#[derive(Event)]
struct LmbReleased {
    position: Vec2,
}

#[derive(Event)]
struct ProcessPieceMove {
    origin_piece: Entity,
    origin_cell: BoardCell,
    origin_piece_translation: Option<Vec2>,

    candidate: CandidateMove,
    request_answers: HashMap<Box<str>, Value>,
}

#[derive(Event)]
struct ReturnPiece {
    entity: Entity,
}

#[derive(Event)]
struct ReturnDraggingPiece;

#[derive(Event)]
pub struct TriggerRippleEffect {
    pub on_cell: BoardCell,
}

#[derive(Event)]
struct SpawnActionMarks {
    cells: Vec<BoardCell>,
}

#[derive(Event)]
struct DespawnActionMarks;

#[derive(Event, Resource, Default)]
pub struct HoverCell {
    pub cell: Option<BoardCell>,
}

#[derive(Event)]
struct RmbPressed {
    position: Vec2,
}

#[derive(Event)]
struct RmbReleased {
    position: Vec2,
}

#[derive(Event)]
struct RemoveUserHihglights;

#[derive(Event)]
struct MakeRequest;

#[derive(Event)]
struct PointerHover {
    position: Vec2,
}

#[derive(Resource, Default)]
pub enum PointerInteraction {
    #[default]
    Idle,
    WaitingMove {
        selected_piece: Entity,
        has_released: bool,

        origin_cell: BoardCell,
        candidates: Vec<CandidateMove>,
    },
    PerformingRequest {
        candidate_move: CandidateMove,

        request_index: usize,
        request_answers: HashMap<Box<str>, Value>,

        selected_piece: Entity,
        origin_cell: BoardCell,
        origin_piece_translation: Option<Vec2>,
    },
}

impl PointerInteraction {
    fn reset_to_idle(&mut self, commands: &mut Commands) {
        match self {
            PointerInteraction::Idle => (),
            PointerInteraction::WaitingMove { .. } => {
                commands.trigger(DespawnActionMarks);
                *self = PointerInteraction::Idle;
            }
            PointerInteraction::PerformingRequest { .. } => {
                *self = PointerInteraction::Idle;
            }
        }
    }

    fn release_piece(&mut self) {
        match self {
            PointerInteraction::Idle => (),
            PointerInteraction::WaitingMove { has_released, .. } => {
                *has_released = true;
            }
            PointerInteraction::PerformingRequest { .. } => (),
        }
    }
}

/// Sets the dragging status for a piece to follow the mouse.
#[derive(Component)]
pub struct DraggingPiece;

#[derive(QueryData)]
#[query_data(mutable)]
struct DraggingPieceData {
    entity: Entity,
    cell: &'static BoardCell,
    transform: &'static mut Transform,
}

fn handle_mouse_interaction(
    mut commands: Commands,
    input: Input,
    board_geometry: Res<BoardGeometry>,
) {
    let (camera, camera_transform) = input.camera.into_inner();
    let Some(position) = input.window.cursor_position().and_then(|cursor_position| {
        camera
            .viewport_to_world_2d(camera_transform, cursor_position)
            .ok()
    }) else {
        return;
    };

    commands.trigger(HoverCell {
        cell: board_geometry.locate_cell(position),
    });
    commands.trigger(PointerHover { position });

    if input.buttons.just_pressed(MouseButton::Left) {
        commands.trigger(LmbPressed { position });
    } else if input.buttons.just_released(MouseButton::Left) {
        commands.trigger(LmbReleased { position });
    }

    if input.buttons.just_pressed(MouseButton::Right) {
        commands.trigger(RmbPressed { position });
    } else if input.buttons.just_released(MouseButton::Right) {
        commands.trigger(RmbReleased { position });
    }
}

fn outline_square_on_hover(
    event: On<HoverCell>,

    pointer_interaction: Res<PointerInteraction>,
    board_geometry: Res<BoardGeometry>,
    board_entities: Res<BoardEntities>,

    mut hover_cell: ResMut<HoverCell>,
    outline_marker: Single<(&mut Transform, &mut Visibility), With<CellOutlineMarker>>,

    dragging_piece_query: Query<(), With<DraggingPiece>>,
) {
    let (mut outline_transform, mut outline_visibility) = outline_marker.into_inner();

    let mut hide_outline = |hover_cell: &mut HoverCell| {
        *outline_visibility = Visibility::Hidden;
        hover_cell.cell = None;
    };

    let Some(cell) = &event.cell else {
        if hover_cell.cell.is_some() {
            hide_outline(&mut hover_cell);
        }

        return;
    };

    match (&*pointer_interaction, board_entities.pieces.get(cell)) {
        (PointerInteraction::WaitingMove { selected_piece, .. }, None)
            if dragging_piece_query.get(*selected_piece).is_ok() => {}
        (_, None) => {
            hide_outline(&mut hover_cell);
            return;
        }
        _ => (),
    }

    if hover_cell
        .cell
        .as_ref()
        .is_some_and(|last_hovered| last_hovered == cell)
    {
        return;
    }

    outline_transform.translation = board_geometry.cell_position(cell).extend(OUTLINE_MARK_Z);
    outline_transform.scale = Vec3::splat(board_geometry.cell_size());
    *outline_visibility = Visibility::Visible;

    hover_cell.cell = Some(cell.clone());
}

fn on_piece_drag(
    event: On<LmbPressed>,

    mut commands: Commands,
    mut pointer_interaction: ResMut<PointerInteraction>,

    board_and_pieces: BoardAndPieces,
    mut chess_game_engine: ResMut<ChessGameEngine>,
) {
    let Some(selected_cell) = board_and_pieces.geometry.locate_cell(event.position) else {
        return;
    };

    if matches!(
        &*pointer_interaction,
        PointerInteraction::PerformingRequest { .. }
    ) {
        return;
    }

    commands.trigger(RemoveUserHihglights);

    match &*pointer_interaction {
        PointerInteraction::WaitingMove {
            selected_piece,
            origin_cell,
            candidates,
            ..
        } if *origin_cell != selected_cell => {
            if let Some(candidate) = candidates
                .iter()
                .find(|candidate| candidate.target_square == selected_cell)
            {
                *pointer_interaction = PointerInteraction::PerformingRequest {
                    candidate_move: candidate.clone(),
                    request_index: 0,
                    request_answers: HashMap::new(),

                    selected_piece: *selected_piece,

                    origin_cell: origin_cell.clone(),
                    origin_piece_translation: None,
                };

                commands.trigger(DespawnActionMarks);
                commands.trigger(MakeRequest);

                return;
            }

            pointer_interaction.reset_to_idle(&mut commands);
        }
        _ => (),
    }

    let Square::Occupied(piece) = &chess_game_engine.board[&selected_cell] else {
        return;
    };

    if piece.color != chess_game_engine.active_color {
        return;
    }

    let Some(piece_entity) = board_and_pieces.entities.pieces.get(&selected_cell) else {
        return;
    };
    commands.entity(*piece_entity).insert(DraggingPiece);

    match &mut *pointer_interaction {
        PointerInteraction::Idle => {
            let candidates = chess_game_engine
                .generate_legal_moves(selected_cell.clone(), &board_and_pieces.chess_vocabulary);

            commands.trigger(SpawnActionMarks {
                cells: candidates
                    .iter()
                    .map(|candidate| candidate.target_square.clone())
                    .collect(),
            });

            *pointer_interaction = PointerInteraction::WaitingMove {
                selected_piece: *piece_entity,
                has_released: false,
                origin_cell: selected_cell,
                candidates,
            };
        }
        PointerInteraction::WaitingMove { has_released, .. } => {
            *has_released = true;
        }
        PointerInteraction::PerformingRequest { .. } => (),
    }
}

fn on_piece_release(
    event: On<LmbReleased>,

    mut commands: Commands,
    mut pointer_interaction: ResMut<PointerInteraction>,

    board_geometry: Res<BoardGeometry>,
    mut dragging_piece_query: Query<DraggingPieceData, With<DraggingPiece>>,
) {
    let PointerInteraction::WaitingMove {
        selected_piece,
        has_released,
        candidates,
        ..
    } = &mut *pointer_interaction
    else {
        return;
    };

    let Ok(dragging_piece_data) = dragging_piece_query.get_mut(*selected_piece) else {
        return;
    };

    let Some(selected_cell) = board_geometry.locate_cell(event.position) else {
        commands.trigger(ReturnDraggingPiece);
        pointer_interaction.reset_to_idle(&mut commands);
        return;
    };

    match candidates
        .iter()
        .find(|candidate| candidate.target_square == selected_cell)
    {
        Some(candidate) => {
            commands.entity(*selected_piece).remove::<DraggingPiece>();

            *pointer_interaction = PointerInteraction::PerformingRequest {
                candidate_move: candidate.clone(),
                request_index: 0,
                request_answers: HashMap::new(),

                selected_piece: *selected_piece,

                origin_cell: dragging_piece_data.cell.clone(),
                origin_piece_translation: Some(dragging_piece_data.transform.translation.xy()),
            };

            commands.trigger(DespawnActionMarks);
            commands.trigger(MakeRequest);
        }
        None => {
            commands.trigger(ReturnDraggingPiece);

            if *has_released && *dragging_piece_data.cell == selected_cell {
                pointer_interaction.reset_to_idle(&mut commands);
            } else {
                pointer_interaction.release_piece();
            }
        }
    }
}

#[derive(Component)]
struct RequestPopUpWindow;

#[derive(Component)]
struct SelectPieceOption;

#[derive(Component)]
struct HoverScale {
    is_hovered: bool,
    max_factor: f32,
    elapsed: f32,
    duration: f32,
}

#[derive(Bundle)]
struct SelectPiecesWindowBundle {
    kind: RequestPopUpWindow,
    mesh: Mesh2d,
    material: MeshMaterial2d<ColorMaterial>,
    transform: Transform,
}

impl SelectPiecesWindowBundle {
    fn new(
        total_options: f32,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<ColorMaterial>,
        board_geometry: &BoardGeometry,
    ) -> Self {
        Self {
            kind: RequestPopUpWindow,
            mesh: Mesh2d(meshes.add(Rectangle::new(total_options, 1.0))),
            material: MeshMaterial2d(materials.add(Color::from(WHITE))),
            transform: Transform::from_translation(
                board_geometry.cell_board_center().extend(REQUEST_UI_Z),
            )
            .with_scale(Vec3::splat(board_geometry.cell_size())),
        }
    }
}

#[derive(Bundle)]
struct SelectPieceOptionBundle {
    kind: SelectPieceOption,
    chess_piece_bundle: ChessPieceBundle,
    hover_scale: HoverScale,
    transform: Transform,
}

impl SelectPieceOptionBundle {
    fn new(piece: ChessPiece, handle: Handle<SvgAsset>, total_options: f32, index: f32) -> Self {
        Self {
            kind: SelectPieceOption,
            chess_piece_bundle: ChessPieceBundle::new(piece, handle),
            hover_scale: HoverScale {
                is_hovered: false,
                max_factor: 1.2,
                elapsed: 0.0,
                duration: 0.2,
            },
            transform: Transform::from_translation(vec3(
                -total_options / 2.0 + 0.5 + 1.0 * index,
                0.0,
                REQUEST_UI_Z,
            )),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_request(
    _event: On<MakeRequest>,

    mut commands: Commands,
    mut pointer_interaction: ResMut<PointerInteraction>,

    board_geometry: Res<BoardGeometry>,

    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,

    chess_vocabulary: ChessVocabulary,
) {
    let PointerInteraction::PerformingRequest {
        candidate_move,
        request_index,
        request_answers,
        origin_cell,
        origin_piece_translation,
        selected_piece,
    } = &*pointer_interaction
    else {
        return;
    };

    if *request_index >= candidate_move.requests.len() {
        commands.trigger(ProcessPieceMove {
            origin_piece: *selected_piece,
            origin_cell: origin_cell.clone(),
            origin_piece_translation: *origin_piece_translation,

            candidate: candidate_move.clone(),
            request_answers: request_answers.clone(),
        });

        pointer_interaction.reset_to_idle(&mut commands);
        return;
    }

    match &candidate_move.requests[*request_index].kind {
        pieces::RequestKind::SelectPiece { variants } => {
            let images = variants
                .iter()
                .map(|value| {
                    let Value::ChessPiece(piece) = value else {
                        unreachable!();
                    };

                    (
                        piece,
                        chess_vocabulary
                            .load_piece_asset(&piece.name)
                            .expect("All chess pieces have to be loaded and existed in vocabulary"),
                    )
                })
                .map(|(piece, asset)| {
                    (
                        piece,
                        match &piece.color {
                            pieces::ChessPieceColor::White => asset.images.white.clone(),
                            pieces::ChessPieceColor::Black => asset.images.black.clone(),
                        },
                    )
                });

            let total_images = images.len() as f32;

            commands
                .spawn(SelectPiecesWindowBundle::new(
                    total_images,
                    &mut meshes,
                    &mut materials,
                    &board_geometry,
                ))
                .with_children(|parent| {
                    for (index, (piece, image)) in images.enumerate() {
                        parent.spawn(SelectPieceOptionBundle::new(
                            piece.clone(),
                            image,
                            total_images,
                            index as f32,
                        ));
                    }
                });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn on_select_piece_in_request_window(
    event: On<LmbPressed>,

    mut commands: Commands,
    mut pointer_interaction: ResMut<PointerInteraction>,

    request_window: Single<
        (Entity, &Mesh2d, &MeshMaterial2d<ColorMaterial>),
        With<RequestPopUpWindow>,
    >,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,

    board_geometry: Res<BoardGeometry>,
    select_pieces: Query<(&ChessPiece, &GlobalTransform), With<SelectPieceOption>>,
) {
    let PointerInteraction::PerformingRequest {
        selected_piece,
        candidate_move,
        request_index,
        request_answers,
        ..
    } = &mut *pointer_interaction
    else {
        return;
    };

    let cell_size = board_geometry.cell_size();

    let (window_entity, mesh, material) = request_window.into_inner();

    let mut despawn_window = || {
        commands.entity(window_entity).despawn();

        meshes.remove(mesh);
        materials.remove(material);
    };

    for (piece, global_transform) in select_pieces {
        let position = global_transform.translation().xy();

        let bottom_left_corner = position - Vec2::splat(cell_size / 2.0);
        let top_right_corner = position + Vec2::splat(cell_size / 2.0);

        if (bottom_left_corner.x..top_right_corner.x).contains(&event.position.x)
            && (bottom_left_corner.y..top_right_corner.y).contains(&event.position.y)
        {
            despawn_window();

            request_answers.insert(
                candidate_move.requests[*request_index].name.clone(),
                Value::ChessPiece(piece.clone()),
            );

            *request_index += 1;

            commands.trigger(MakeRequest);
            return;
        }
    }

    let cell_board_center = board_geometry.cell_board_center();
    let cell_board_size = board_geometry.cell_board_size();
    let bottom_left_corner = cell_board_center - Vec2::splat(cell_board_size / 2.0);
    let top_right_corner = cell_board_center + Vec2::splat(cell_board_size / 2.0);

    if (bottom_left_corner.x..top_right_corner.x).contains(&event.position.x)
        && (bottom_left_corner.y..top_right_corner.y).contains(&event.position.y)
    {
        despawn_window();
        commands.trigger(ReturnPiece {
            entity: *selected_piece,
        });
        pointer_interaction.reset_to_idle(&mut commands);
    }
}

fn hover_select_piece_option(
    event: On<PointerHover>,

    _window: Single<(), With<RequestPopUpWindow>>,
    board_geometry: Res<BoardGeometry>,

    select_pieces: Query<(&mut HoverScale, &GlobalTransform), With<SelectPieceOption>>,
) {
    let cell_size = board_geometry.cell_size();

    for (mut hover_scale, global_transform) in select_pieces {
        let position = global_transform.translation().xy();

        let bottom_left_corner = position - Vec2::splat(cell_size / 2.0);
        let top_right_corner = position + Vec2::splat(cell_size / 2.0);

        hover_scale.is_hovered = (bottom_left_corner.x..top_right_corner.x)
            .contains(&event.position.x)
            && (bottom_left_corner.y..top_right_corner.y).contains(&event.position.y);
    }
}

fn animate_hovered_select_piece_option(
    _window: Single<(), With<RequestPopUpWindow>>,

    time: Res<Time>,
    select_pieces: Query<(&mut HoverScale, &mut Transform), With<SelectPieceOption>>,
) {
    let delta_time = time.delta_secs();
    for (mut hover_scale, mut transform) in select_pieces {
        hover_scale.elapsed = (hover_scale.elapsed
            + if hover_scale.is_hovered {
                delta_time
            } else {
                -delta_time
            })
        .clamp(0.0, hover_scale.duration);

        let progress = hover_scale.elapsed / hover_scale.duration;
        let eased_progress = progress.ease_in_cubic();
        let min_factor = 1.0;

        transform.scale = Vec3::splat(min_factor)
            + Vec3::splat((hover_scale.max_factor - min_factor) * eased_progress);
    }
}

fn process_piece_move(
    event: On<ProcessPieceMove>,

    mut commands: Commands,

    chess_vocabulary: ChessVocabulary,
    mut chess_game_engine: ResMut<ChessGameEngine>,
) {
    match chess_game_engine.make_move(
        &event.candidate,
        MoveProcessingContext {
            origin_cell: event.origin_cell.clone(),
            target_cell: event.candidate.target_square.clone(),
            request_answers: event.request_answers.clone(),
            vocabulary: &chess_vocabulary,
        },
    ) {
        Ok(move_info) => {
            commands.trigger(ProcessMoves {
                origin_cell: event.origin_cell.clone(),
                move_info,
                origin_piece_translation: event.origin_piece_translation,
            });
        }
        Err(err) => {
            error!("{err}");
            commands.trigger(ReturnPiece {
                entity: event.origin_piece,
            });
        }
    }
}

fn move_dragging_piece(
    mut commands: Commands,
    input: Input,
    mut pointer_interaction: ResMut<PointerInteraction>,
    dragging_piece: Single<DraggingPieceData, With<DraggingPiece>>,
) {
    if !input.buttons.pressed(MouseButton::Left) {
        return;
    }

    let (camera, camera_transform) = input.camera.into_inner();
    let mut dragging_piece_data = dragging_piece.into_inner();

    let cursor_position = match input.window.cursor_position() {
        Some(position) => position,
        None => {
            commands.trigger(ReturnDraggingPiece);
            pointer_interaction.release_piece();
            return;
        }
    };

    let Ok(world_position) = camera.viewport_to_world_2d(camera_transform, cursor_position) else {
        return;
    };

    dragging_piece_data.transform.translation = world_position.extend(DRAGGING_PIECE_Z);
}

/// Returns the dragging piece to its intial position and removes the dragging status (component).
///
/// In fact, it has a small intersection with [`PointerInteraction`], but they solves different
/// problems. Therefore the [`PointerInteraction`] cannot manage entity's information.
fn return_dragging_piece(
    _event: On<ReturnDraggingPiece>,

    mut commands: Commands,

    board_geometry: Res<BoardGeometry>,
    mut dragging_piece: Single<DraggingPieceData, With<DraggingPiece>>,
) {
    commands
        .entity(dragging_piece.entity)
        .remove::<DraggingPiece>();

    dragging_piece.transform.translation = board_geometry
        .cell_position(dragging_piece.cell)
        .extend(PIECE_Z);

    commands.trigger(TriggerRippleEffect {
        on_cell: dragging_piece.cell.clone(),
    });
}

/// Returns the piece to its intial position.
///
/// In fact, it has a small intersection with [`PointerInteraction`], but they solves different
/// problems. Therefore the [`PointerInteraction`] cannot manage entity's information.
fn return_piece(
    event: On<ReturnPiece>,

    mut commands: Commands,

    board_geometry: Res<BoardGeometry>,
    mut pieces: Query<(&BoardCell, &mut Transform), With<ChessPiece>>,
) {
    if let Ok((cell, mut transform)) = pieces.get_mut(event.entity) {
        transform.translation = board_geometry.cell_position(cell).extend(PIECE_Z);

        commands.trigger(TriggerRippleEffect {
            on_cell: cell.clone(),
        });
    }
}

#[derive(Component)]
enum ActionMark {
    Circle,
    Ring,
}

impl ActionMark {
    fn scale_by_cell_size(&self, cell_size: f32) -> f32 {
        match self {
            ActionMark::Circle => cell_size * 0.3,
            ActionMark::Ring => cell_size,
        }
    }
}

#[derive(Component)]
struct ActionMarkAppearance {
    scale: f32,
    duration: f32,
    elapsed: f32,
    direction: AnimationDirection,
}

enum AnimationDirection {
    Enter,
    Exit,
}

fn spawn_action_marks(
    event: On<SpawnActionMarks>,
    mut commands: Commands,

    board_geometry: Res<BoardGeometry>,
    board_entities: Res<BoardEntities>,
    interaction_materials: Res<InteractionMaterials>,
) {
    let cell_size = board_geometry.cell_size();

    for cell in &event.cells {
        let (mesh, mark) = if board_entities.pieces.get(cell).is_some() {
            (
                Mesh2d(interaction_materials.action_ring.clone()),
                ActionMark::Ring,
            )
        } else {
            (
                Mesh2d(interaction_materials.action_circle.clone()),
                ActionMark::Circle,
            )
        };

        commands.spawn((
            mesh,
            cell.clone(),
            MeshMaterial2d(interaction_materials.action_color.clone()),
            Transform::from_translation(board_geometry.cell_position(cell).extend(BOARD_MARKS_Z)),
            ActionMarkAppearance {
                scale: mark.scale_by_cell_size(cell_size),
                duration: 0.08,
                elapsed: 0.0,
                direction: AnimationDirection::Enter,
            },
            mark,
        ));
    }
}

fn despawn_action_marks(
    _event: On<DespawnActionMarks>,
    mut commands: Commands,
    action_marks: Query<(Entity, &Transform), With<ActionMark>>,
) {
    for (mark_entity, transform) in action_marks {
        commands.entity(mark_entity).insert(ActionMarkAppearance {
            scale: transform.scale.x,
            duration: 0.08,
            elapsed: 0.0,
            direction: AnimationDirection::Exit,
        });
    }
}

fn action_mark_appearance(
    mut commands: Commands,
    marks: Query<(Entity, &mut ActionMarkAppearance, &mut Transform), With<ActionMark>>,
    time: Res<Time>,
) {
    let delta_secs = time.delta_secs();

    for (mark_entity, mut animation_info, mut transform) in marks {
        animation_info.elapsed = (animation_info.elapsed + delta_secs).min(animation_info.duration);

        let mut progress = animation_info.elapsed / animation_info.duration;

        if matches!(animation_info.direction, AnimationDirection::Exit) {
            progress = 1.0 - progress;
        }

        transform.scale = Vec3::splat(progress * animation_info.scale);

        if animation_info.elapsed == animation_info.duration {
            match animation_info.direction {
                AnimationDirection::Enter => {
                    commands
                        .entity(mark_entity)
                        .remove::<ActionMarkAppearance>();
                }
                AnimationDirection::Exit => commands.entity(mark_entity).despawn(),
            }
        }
    }
}

#[allow(clippy::type_complexity)]
fn resize_action_marks(
    board_geometry: Res<BoardGeometry>,
    action_marks: Query<
        (&ActionMark, &BoardCell, &mut Transform),
        (With<ActionMark>, Without<ActionMarkAppearance>),
    >,
) {
    for (mark, cell, mut transform) in action_marks {
        transform.translation = board_geometry.cell_position(cell).extend(BOARD_MARKS_Z);
        transform.scale = Vec3::splat(mark.scale_by_cell_size(board_geometry.cell_size()));
    }
}

#[derive(Resource, Default)]
struct BoardHighlights {
    highlight_cell: Handle<Mesh>,

    red_highlight: Handle<ColorMaterial>,
    green_highlight: Handle<ColorMaterial>,

    arrow_cache: HashMap<(BoardCell, BoardCell), Handle<Mesh>>,
}

impl BoardHighlights {
    fn arrow(
        &mut self,
        start: &BoardCell,
        end: &BoardCell,
        meshes: &mut Assets<Mesh>,
    ) -> Handle<Mesh> {
        const SHAFT_WIDTH: f32 = 0.25;
        const HEAD_WIDTH: f32 = 0.5;
        const HEAD_LENGTH: f32 = 0.3;
        const INDICES: [u32; 9] = [
            // Shaft
            0, 1, 2, //
            0, 2, 3, // Arrowhead
            4, 5, 6,
        ];

        if let Some(arrow_handle) = self.arrow_cache.get(&(start.clone(), end.clone())) {
            return arrow_handle.clone();
        }

        let mut origin = vec2(0.0, 0.0);
        let destination = vec2(end.col.as_index() as f32, -(end.row.as_index() as f32))
            - vec2(start.col.as_index() as f32, -(start.row.as_index() as f32));

        let direction = (destination - origin).normalize();
        let perpendicular = Vec2::new(-direction.y, direction.x);

        origin = direction * 0.4;

        let head_base = destination - direction * HEAD_LENGTH;

        let shaft_offset = perpendicular * (SHAFT_WIDTH / 2.0);
        let head_offset = perpendicular * (HEAD_WIDTH / 2.0);

        let positions = [
            origin - shaft_offset,
            head_base - shaft_offset,
            head_base + shaft_offset,
            origin + shaft_offset,
            head_base - head_offset,
            destination,
            head_base + head_offset,
        ];

        let arrow_handle = meshes.add(
            Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            )
            .with_inserted_attribute(
                Mesh::ATTRIBUTE_POSITION,
                positions.map(|p| p.extend(HIGHLIGHT_ARROW_Z)).to_vec(),
            )
            .with_inserted_indices(Indices::U32(INDICES.to_vec())),
        );

        self.arrow_cache
            .insert((start.clone(), end.clone()), arrow_handle.clone());

        arrow_handle
    }
}

#[derive(Resource, Default)]
struct HighlightStorage {
    start_cell: Option<BoardCell>,

    highlighted_cells: HashMap<BoardCell, Entity>,
    highlighted_arrows: HashMap<(BoardCell, BoardCell), Entity>,
}

fn initialize_board_highlights(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
) {
    commands.insert_resource(BoardHighlights {
        highlight_cell: meshes.add(Rectangle::new(1.0, 1.0)),

        red_highlight: materials.add(Color::from(RED.with_alpha(0.6))),
        green_highlight: materials.add(Color::from(GREEN.with_alpha(0.6))),

        arrow_cache: HashMap::new(),
    });
}

fn register_highlight_start_cell(
    event: On<RmbPressed>,
    board_geometry: Res<BoardGeometry>,
    mut highlight_storage: ResMut<HighlightStorage>,
) {
    highlight_storage.start_cell = board_geometry.locate_cell(event.position);
}

#[derive(Component)]
struct HighlightedCell;

#[derive(Component)]
struct HighlightedArrow;

fn make_highlight(
    event: On<RmbReleased>,
    mut commands: Commands,
    board_geometry: Res<BoardGeometry>,
    mut board_highlights: ResMut<BoardHighlights>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut highlight_storage: ResMut<HighlightStorage>,
) {
    let Some(start_cell) = highlight_storage.start_cell.clone() else {
        return;
    };

    let Some(end_cell) = board_geometry.locate_cell(event.position) else {
        highlight_storage.start_cell = None;
        return;
    };

    let position = board_geometry.cell_position(&start_cell);

    if start_cell == end_cell {
        if let Some(entity) = highlight_storage.highlighted_cells.remove(&start_cell) {
            commands.entity(entity).despawn();
        } else {
            highlight_storage.highlighted_cells.insert(
                start_cell.clone(),
                commands
                    .spawn((
                        HighlightedCell,
                        start_cell,
                        Mesh2d(board_highlights.highlight_cell.clone()),
                        MeshMaterial2d(board_highlights.red_highlight.clone()),
                        Transform::from_translation(position.extend(BOARD_MARKS_Z))
                            .with_scale(Vec3::splat(board_geometry.cell_size())),
                    ))
                    .id(),
            );
        }
    } else {
        if let Some(entity) = highlight_storage
            .highlighted_arrows
            .remove(&(start_cell.clone(), end_cell.clone()))
        {
            commands.entity(entity).despawn();
        } else {
            highlight_storage.highlighted_arrows.insert(
                (start_cell.clone(), end_cell.clone()),
                commands
                    .spawn((
                        HighlightedArrow,
                        start_cell.clone(),
                        Mesh2d(board_highlights.arrow(&start_cell, &end_cell, &mut meshes)),
                        MeshMaterial2d(board_highlights.green_highlight.clone()),
                        Transform::from_translation(position.extend(HIGHLIGHT_ARROW_Z))
                            .with_scale(Vec3::splat(board_geometry.cell_size())),
                    ))
                    .id(),
            );
        }
    }
}

fn remove_user_hihglights(
    _event: On<RemoveUserHihglights>,
    mut commands: Commands,
    mut highlight_storage: ResMut<HighlightStorage>,
) {
    for (_cell, entity) in std::mem::take(&mut highlight_storage.highlighted_cells) {
        commands.entity(entity).despawn();
    }

    for (_start_end, entity) in std::mem::take(&mut highlight_storage.highlighted_arrows) {
        commands.entity(entity).despawn();
    }
}

#[allow(clippy::type_complexity)]
fn resize_user_highlights(
    board_geometry: Res<BoardGeometry>,
    user_highlights: Query<
        (&BoardCell, &mut Transform),
        Or<(With<HighlightedCell>, With<HighlightedArrow>)>,
    >,
) {
    let cell_size = board_geometry.cell_size();

    for (cell, mut transform) in user_highlights {
        transform.translation = board_geometry.cell_position(cell).extend(BOARD_MARKS_Z);
        transform.scale = Vec3::splat(cell_size);
    }
}

#[derive(Resource)]
struct RippleResources {
    mesh: Handle<Mesh>,
}

fn initialize_ripple_resources(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>) {
    commands.insert_resource(RippleResources {
        mesh: meshes.add(Rectangle::new(1.0, 1.0)),
    });
}

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
struct RippleMaterial {
    #[uniform(0)]
    color: LinearRgba,

    #[uniform(1)]
    radius: f32,
}

impl Material2d for RippleMaterial {
    fn fragment_shader() -> bevy::shader::ShaderRef {
        "shaders/ripple.wesl".into()
    }

    fn alpha_mode(&self) -> bevy::sprite_render::AlphaMode2d {
        bevy::sprite_render::AlphaMode2d::Blend
    }
}

#[derive(Component)]
struct RippleEffect {
    elapsed: f32,
    duration: f32,
    material: Handle<RippleMaterial>,
}

impl RippleEffect {
    const ALPHA: f32 = 0.6;
}

fn trigger_ripple_effect(
    event: On<TriggerRippleEffect>,

    mut commands: Commands,
    mut materials: ResMut<Assets<RippleMaterial>>,

    board_geometry: Res<BoardGeometry>,
    ripple_resources: Res<RippleResources>,
) {
    let translation = board_geometry
        .cell_position(&event.on_cell)
        .extend(BOARD_MARKS_Z);

    let material = materials.add(RippleMaterial {
        color: Color::srgba(0.5, 0.5, 0.5, RippleEffect::ALPHA).into(),
        radius: 0.0,
    });

    commands.spawn((
        event.on_cell.clone(),
        Mesh2d(ripple_resources.mesh.clone()),
        MeshMaterial2d(material.clone()),
        RippleEffect {
            elapsed: 0.0,
            duration: 0.4,
            material,
        },
        Transform::from_translation(translation)
            .with_scale(Vec3::splat(board_geometry.cell_size())),
    ));
}

fn animate_ripples(
    mut commands: Commands,
    time: Res<Time>,
    mut materials: ResMut<Assets<RippleMaterial>>,
    ripples: Query<(Entity, &mut RippleEffect)>,
) {
    const MAX_RADIUS: f32 = 0.5 * std::f32::consts::SQRT_2;

    for (entity, mut ripple) in ripples {
        ripple.elapsed = (ripple.elapsed + time.delta_secs()).min(ripple.duration);

        let progress = ripple.elapsed / ripple.duration;
        let eased_progress = progress.ease_out_sine();

        let alpha = RippleEffect::ALPHA * (1.0 - eased_progress);
        let radius = MAX_RADIUS * eased_progress;

        if let Some(mut material) = materials.get_mut(&ripple.material) {
            material.color.alpha = alpha;
            material.radius = radius;
        }

        if progress >= 1.0 {
            commands.entity(entity).despawn();
            materials.remove(&ripple.material);
        }
    }
}

fn resize_ripples(
    board_geometry: Res<BoardGeometry>,
    ripples: Query<(&BoardCell, &mut Transform), With<RippleEffect>>,
) {
    let cell_size = board_geometry.cell_size();

    for (cell, mut transform) in ripples {
        transform.translation = board_geometry.cell_position(cell).extend(BOARD_MARKS_Z);
        transform.scale = Vec3::splat(cell_size);
    }
}
