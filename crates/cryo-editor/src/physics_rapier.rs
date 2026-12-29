//! The Rapier physics engine behind the same components as Cryo's own physics: stable stacks
//! of boxes, joints, a character controller that climbs steps, continuous collision
//! detection for fast bodies, and collision layers.
//!
//! The Rapier world lives next to the scene and is kept in step with it every frame: bodies
//! are created when an entity gets a Physics component and rebuilt when its shape changes;
//! scripts keep moving entities and setting velocities as they always did.

use crate::physics::{collider_box, ride, stand, Contact};
use crate::ragdoll::{is_piece, Doll, Fall};
use crate::scene::{BodyKind, ColliderShape, JointKind, Scene};
use crate::walker::{upright, Hit, Walker, SKIN};
use glam::{Quat, Vec3};
use rapier3d::prelude as rp;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

type RVec = rapier3d::math::Vector;
type RQuat = rapier3d::math::Rotation;

pub(crate) fn rv(v: Vec3) -> RVec {
    RVec::new(v.x, v.y, v.z)
}
pub(crate) fn gv(v: RVec) -> Vec3 {
    Vec3::new(v.x, v.y, v.z)
}
pub(crate) fn rq(q: Quat) -> RQuat {
    RQuat::from_xyzw(q.x, q.y, q.z, q.w)
}
pub(crate) fn gq(q: RQuat) -> Quat {
    Quat::from_xyzw(q.x, q.y, q.z, q.w)
}
pub(crate) fn pose(pos: Vec3, rot: Quat) -> rapier3d::math::Pose {
    rapier3d::math::Pose::from_parts(rv(pos), rq(rot))
}

struct Link {
    body: rp::RigidBodyHandle,
    collider: rp::ColliderHandle,
    /// Hash of everything that needs the body rebuilt when it changes.
    sig: u64,
    /// World pose last written to the entity (to notice when a script moved it).
    pos: Vec3,
    rot: Quat,
    /// Where the collider sits from the entity's origin (world-space size, entity rotation).
    offset: Vec3,
    dynamic: bool,
    character: bool,
}

struct JointLink {
    handle: rp::ImpulseJointHandle,
    bodies: (rp::RigidBodyHandle, rp::RigidBodyHandle),
    sig: u64,
    /// The fixed body the joint holds on to when it is attached to the world.
    anchor_body: Option<rp::RigidBodyHandle>,
}

/// Holds on to the triangles or the terrain a cached shape was made from.
type KeepAlive = Box<dyn std::any::Any + Send + Sync>;

/// The shape of a Mesh collider or of a terrain with a size. Large ones take long to make.
pub struct Solid {
    key: u64,
    shape: rp::SharedShape,
    keep: KeepAlive,
}

impl Solid {
    /// Which shape it is: of these triangles, with this size. (Sizes read back from a place in the
    /// world wobble in the last digits.)
    fn key(p: &crate::scene::Physics, scale: Vec3) -> u64 {
        let data = p.mesh.as_ref().map(|m| std::sync::Arc::as_ptr(m) as usize).or(p.terrain.as_ref().map(|t| std::sync::Arc::as_ptr(t) as usize));
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (data, scale.to_array().map(|x| x.to_bits().wrapping_add(0x200) >> 10)).hash(&mut h);
        h.finish()
    }

    fn new(p: &crate::scene::Physics, scale: Vec3, center: Vec3, half: Vec3) -> Solid {
        let made;
        let triangles: &[[Vec3; 3]] = match (&p.mesh, &p.terrain) {
            (Some(m), _) => m,
            (None, Some(t)) => {
                made = terrain_triangles(t);
                &made
            }
            _ => &[],
        };
        // the body sits at the collider's centre: the triangles go around it
        let corners: Vec<RVec> = triangles.iter().flatten().map(|v| rv((*v - center) * scale)).collect();
        let faces: Vec<[u32; 3]> = (0..triangles.len() as u32).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
        let shape = rp::SharedShape::trimesh_with_flags(corners, faces, rp::TriMeshFlags::FIX_INTERNAL_EDGES | rp::TriMeshFlags::MERGE_DUPLICATE_VERTICES)
            .unwrap_or_else(|_| rp::SharedShape::cuboid(half.x, half.y, half.z));
        let keep: KeepAlive = match (&p.mesh, &p.terrain) {
            (Some(m), _) => Box::new(m.clone()),
            (None, t) => Box::new(t.clone()),
        };
        Solid { key: Solid::key(p, scale), shape, keep }
    }

    /// The ones that a scene needs when it is put somewhere in the world, made ahead of time.
    pub fn of_scene(scene: &Scene, world: glam::Mat4) -> Vec<Solid> {
        let mut out: Vec<Solid> = vec![];
        for e in &scene.entities {
            let Some(p) = e.physics.as_ref().filter(|p| is_solid(p)) else { continue };
            let (scale, _, _) = (world * scene.world_matrix(e.id)).to_scale_rotation_translation();
            let (center, base) = collider_box(e);
            if !out.iter().any(|s| s.key == Solid::key(p, scale)) {
                out.push(Solid::new(p, scale, center, half_of(base, scale)));
            }
        }
        out
    }
}

/// Whether the collider is made of triangles.
fn is_solid(p: &crate::scene::Physics) -> bool {
    p.collider == ColliderShape::Mesh && p.kind != BodyKind::Dynamic && (p.mesh.is_some() || p.terrain.is_some())
}

fn half_of(base: Vec3, scale: Vec3) -> Vec3 {
    (base * scale.abs()).max(Vec3::splat(0.005))
}

/// Rapier's world for one scene.
pub struct RapierWorld {
    w: rp::PhysicsWorld,
    links: HashMap<u64, Link>,
    joints: HashMap<u64, JointLink>,
    /// Trimeshes of terrains and mesh colliders, by the address of their data (kept along: an
    /// address that was freed could be given to another model).
    meshes: HashMap<u64, (rp::SharedShape, KeepAlive)>,
    /// The ones that nobody uses may go.
    tidy: bool,
    /// Bodies created or moved since the last step, which rays do not see in place yet.
    stale: Vec<rp::RigidBodyHandle>,
    /// The models that fell like rag dolls, and how many did in all.
    dolls: BTreeMap<u64, Doll>,
    falls: u32,
}

impl Default for RapierWorld {
    fn default() -> Self {
        RapierWorld { w: rp::PhysicsWorld::default(), links: HashMap::new(), joints: HashMap::new(), meshes: HashMap::new(), tidy: false, stale: vec![], dolls: BTreeMap::new(), falls: 0 }
    }
}

/// The solid things on some layers.
fn solid(mask: u32) -> rp::QueryFilter<'static> {
    let layers = rp::InteractionGroups::new(rp::Group::ALL, rp::Group::from_bits_retain(mask), rp::InteractionTestMode::And);
    rp::QueryFilter::default().exclude_sensors().groups(layers)
}

/// Whether a model is one that fell like a rag doll.
fn is_limp(scene: &Scene, model: u64) -> bool {
    scene.get(model).and_then(|e| e.mesh.as_ref()).is_some_and(|m| m.anim.limp.is_some())
}

/// Whether a shape is there, and not of a certain object.
fn all_but(ignore: Option<u64>) -> impl Fn(rp::ColliderHandle, &rp::Collider) -> bool {
    move |_, c| c.is_enabled() && Some(c.user_data as u64) != ignore
}

/// Whether a shape is of anything but someone who fell.
fn no_piece(_: rp::ColliderHandle, c: &rp::Collider) -> bool {
    !is_piece(c.user_data)
}

fn groups(p: &crate::scene::Physics) -> rp::InteractionGroups {
    rp::InteractionGroups::new(
        rp::Group::from_bits_retain(1 << p.layer.min(15)),
        rp::Group::from_bits_retain(p.mask),
        rp::InteractionTestMode::And,
    )
}

/// The pieces of who fell pass through some others of the same body, through what it wears, and
/// through who walks (a foot would press them into the ground).
struct Pieces<'a>(&'a BTreeMap<u64, Doll>, &'a HashMap<u64, Link>);

impl rp::PhysicsHooks for Pieces<'_> {
    fn filter_contact_pair(&self, pair: &rp::PairFilterContext) -> Option<rp::SolverFlags> {
        let label = |c| pair.colliders.get(c).map_or(0, |c| c.user_data);
        let (a, b) = (label(pair.collider1), label(pair.collider2));
        let doll = |x| self.0.values().find(|d| d.is_mine(x));
        let stops = |d: &Doll, other: u64| !d.holds(other) && !self.1.get(&other).is_some_and(|l| l.character);
        let stop = match (doll(a), doll(b)) {
            (Some(d), Some(_)) if d.is_mine(b) => d.meet(a, b),
            (Some(d), None) => stops(d, b as u64),
            (None, Some(d)) => stops(d, a as u64),
            _ => true,
        };
        stop.then_some(rp::SolverFlags::COMPUTE_RIGID_IMPULSES)
    }
}

impl RapierWorld {
    /// Brings the Rapier world in line with the scene: new, changed and removed bodies, poses
    /// and velocities set by scripts. Bodies created or moved are noted in `stale`.
    fn sync_in(&mut self, scene: &Scene) {
        self.w.gravity = RVec::new(0.0, scene.gravity, 0.0);
        let gone: Vec<u64> = self.dolls.keys().copied().filter(|id| !is_limp(scene, *id)).collect();
        for id in gone {
            self.dolls.remove(&id).into_iter().for_each(|d| d.remove(&mut self.w));
        }
        for (id, doll) in &mut self.dolls {
            doll.show(&mut self.w, scene.is_visible(*id));
            self.stale.extend(doll.go_along(&mut self.w, scene));
        }
        let mut alive = std::collections::HashSet::new();
        for e in &scene.entities {
            let Some(p) = e.physics.as_ref().filter(|p| !p.fallen) else { continue };
            if !scene.is_visible(e.id) {
                continue;
            }
            let world = scene.world_matrix(e.id);
            if crate::scene::inverse_of(world).is_none() {
                continue;
            }
            alive.insert(e.id);
            let (scale, rot, pos) = world.to_scale_rotation_translation();
            let (center, base) = collider_box(e);
            let half = half_of(base, scale);
            let offset = rot * (center * scale);
            let dynamic = p.kind == BodyKind::Dynamic;
            let mesh_ptr = p.mesh.as_ref().map(|m| std::sync::Arc::as_ptr(m) as usize).or(p.terrain.as_ref().map(|t| std::sync::Arc::as_ptr(t) as usize));
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (
                std::mem::discriminant(&p.kind),
                std::mem::discriminant(&p.collider),
                p.is_trigger,
                p.character,
                p.can_rotate,
                p.ccd,
                p.layer,
                p.mask,
                mesh_ptr,
            )
                .hash(&mut h);
            // rounded: the scale read back from a turning body wobbles in the last digits
            for x in [half.x, half.y, half.z, scale.x, scale.y, scale.z, p.friction, p.bounciness] {
                ((x * 1000.0).round() as i64).hash(&mut h);
            }
            let sig = h.finish();
            if self.links.get(&e.id).map(|l| l.sig != sig).unwrap_or(false) {
                self.remove(e.id);
            }
            if !self.links.contains_key(&e.id) {
                let link = self.create(e.id, p, pos, rot, scale, half, center, sig);
                self.stale.push(link.body);
                self.links.insert(e.id, link);
            }
            let l = self.links.get_mut(&e.id).unwrap();
            // Update offset before applying any teleport/kinematic pose so rotated off-center colliders stay exact.
            l.offset = offset;
            // (what the scene stores goes through degrees and back: ignore that rounding)
            let moved = l.pos.distance_squared(pos) > 1e-6 || l.rot.angle_between(rot) > 2e-3;
            if moved {
                self.stale.push(l.body);
            }
            let Some(b) = self.w.bodies.get_mut(l.body) else { continue };
            if l.character {
                // moved by the controller in `step`; a script teleport still applies
                if moved {
                    b.set_position(pose(pos + l.offset, rot), true);
                }
            } else if dynamic {
                if moved {
                    b.set_position(pose(pos + l.offset, rot), true);
                }
                // only what a script changed: touching the solver's own values every frame
                // would throw away what it carries from one step to the next
                if gv(b.linvel()).distance_squared(p.velocity) > 1e-6 {
                    b.set_linvel(rv(p.velocity), true);
                }
                if p.can_rotate && gv(b.angvel()).distance_squared(p.angular) > 1e-6 {
                    b.set_angvel(rv(p.angular), true);
                }
                let g = if p.use_gravity { 1.0 } else { 0.0 };
                if b.gravity_scale() != g {
                    b.set_gravity_scale(g, true);
                }
            } else if moved {
                // a static body moved by a script or a clip: it becomes kinematic and pushes
                // dynamic bodies out of its way
                if b.body_type() == rp::RigidBodyType::Fixed {
                    b.set_body_type(rp::RigidBodyType::KinematicPositionBased, true);
                }
                b.set_next_kinematic_position(pose(pos + l.offset, rot));
            }
            l.pos = pos;
            l.rot = rot;
        }
        let gone: Vec<u64> = self.links.keys().copied().filter(|id| !alive.contains(id)).collect();
        for id in gone {
            self.remove(id);
        }
        if std::mem::take(&mut self.tidy) {
            self.meshes.retain(|_, (shape, _)| std::sync::Arc::strong_count(&shape.0) > 1);
        }
        self.sync_joints(scene);
    }

    /// Takes shapes made ahead of time.
    pub fn know(&mut self, solids: Vec<Solid>) {
        self.meshes.extend(solids.into_iter().map(|s| (s.key, (s.shape, s.keep))));
    }

    /// Forgets the shapes that nobody uses any more.
    pub fn tidy(&mut self) {
        self.tidy = true;
    }

    /// Brings the scene in and puts new and moved bodies where rays and overlaps look for them.
    fn sync_for_query(&mut self, scene: &Scene) {
        self.sync_in(scene);
        self.place_stale();
    }

    /// Updates the search tree for the bodies in `stale` only. (Rapier's `detect_collisions`
    /// would do it too, but it also swallows what the next step has to know: which bodies are
    /// new, woke up or changed type.)
    fn place_stale(&mut self) {
        for body in std::mem::take(&mut self.stale) {
            let Some(b) = self.w.bodies.get(body) else { continue };
            let at = *b.position();
            for &c in b.colliders() {
                let Some(co) = self.w.colliders.get_mut(c) else { continue };
                let place = at * co.position_wrt_parent().copied().unwrap_or(rp::Pose::IDENTITY);
                co.set_position(place);
                let aabb = co.compute_broad_phase_aabb(&self.w.integration_parameters, &self.w.bodies);
                if aabb.mins.is_finite() && aabb.maxs.is_finite() {
                    self.w.broad_phase.set_aabb(&self.w.integration_parameters, c, aabb);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn create(&mut self, id: u64, p: &crate::scene::Physics, pos: Vec3, rot: Quat, scale: Vec3, half: Vec3, center: Vec3, sig: u64) -> Link {
        let offset = rot * (center * scale);
        let dynamic = p.kind == BodyKind::Dynamic;
        let character = p.character && dynamic;
        let body = if character {
            rp::RigidBodyBuilder::kinematic_position_based()
        } else if dynamic {
            let mut b = rp::RigidBodyBuilder::dynamic().ccd_enabled(p.ccd).linvel(rv(p.velocity));
            if !p.can_rotate {
                b = b.lock_rotations();
            }
            b
        } else {
            rp::RigidBodyBuilder::fixed()
        }
        .pose(pose(pos + offset, rot))
        .user_data(id as u128)
        .build();
        let shape = match p.collider {
            ColliderShape::Sphere => rp::SharedShape::ball((half.max_element() - if character { SKIN } else { 0.0 }).max(0.005)),
            ColliderShape::Mesh if is_solid(p) => {
                let key = Solid::key(p, scale);
                let new = || {
                    let made = Solid::new(p, scale, center, half);
                    (made.shape, made.keep)
                };
                self.meshes.entry(key).or_insert_with(new).0.clone()
            }
            _ if character => {
                // round, to climb steps and slide along walls smoothly: a capsule, or a disc for
                // what is wider than it is tall
                let (r, tall) = (half.x.min(half.z) - SKIN, half.y - SKIN);
                if tall > r + 0.01 {
                    rp::SharedShape::capsule_y(tall - r.max(0.005), r.max(0.005))
                } else {
                    let round = (tall.min(r) * 0.9).max(0.005);
                    rp::SharedShape::round_cylinder((tall - round).max(0.001), (r - round).max(0.001), round)
                }
            }
            _ => rp::SharedShape::cuboid(half.x, half.y, half.z),
        };
        let mut cb = rp::ColliderBuilder::new(shape)
            // (what never falls needs no weight, that takes long to find out for so many triangles)
            .density(if is_solid(p) { 0.0 } else { 1.0 })
            .friction(p.friction)
            .restitution(p.bounciness)
            .sensor(p.is_trigger)
            .collision_groups(groups(p))
            .user_data(id as u128);
        if p.is_trigger || character {
            // triggers and characters also notice static and kinematic things
            cb = cb.active_collision_types(rp::ActiveCollisionTypes::all());
        }
        if character && cb.shape.as_round_cylinder().is_some() {
            // (Rapier weighs only what is inside of the rounding: nearly nothing)
            cb = cb.mass(std::f32::consts::PI * half.x.min(half.z).powi(2) * 2.0 * half.y);
        }
        let (body, collider) = self.w.insert(body, cb);
        Link { body, collider, sig, pos, rot, offset, dynamic: dynamic && !character, character }
    }

    fn remove(&mut self, id: u64) {
        if let Some(l) = self.links.remove(&id) {
            self.w.remove_body_with_colliders(l.body, true);
        }
    }

    fn sync_joints(&mut self, scene: &Scene) {
        let mut alive = std::collections::HashSet::new();
        for e in &scene.entities {
            let Some(j) = e.physics.as_ref().and_then(|p| p.joint.as_ref()) else { continue };
            let Some(a) = self.links.get(&e.id).map(|l| l.body) else { continue };
            let b = if j.other == 0 { None } else { self.links.get(&j.other).map(|l| l.body) };
            if j.other != 0 && b.is_none() {
                continue;
            }
            alive.insert(e.id);
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (
                std::mem::discriminant(&j.kind),
                j.other,
                j.anchor.map(f32::to_bits),
                j.axis.map(f32::to_bits),
                j.limits.map(f32::to_bits),
                j.length.to_bits(),
                j.stiffness.to_bits(),
                j.damping.to_bits(),
            )
                .hash(&mut h);
            let sig = h.finish();
            let same = self.joints.get(&e.id).map(|jl| jl.sig == sig && jl.bodies.0 == a && (b.is_none() || Some(jl.bodies.1) == b)).unwrap_or(false);
            if same {
                continue;
            }
            self.remove_joint(e.id);
            // the anchor in world space, then in each body's space
            let world = scene.world_matrix(e.id);
            let anchor = world.transform_point3(Vec3::from(j.anchor));
            let axis_world = world.transform_vector3(Vec3::from(j.axis)).normalize_or(Vec3::Y);
            let (b2, anchor_body) = match b {
                Some(b) => (b, None),
                None => {
                    let fixed = self.w.insert_body(rp::RigidBodyBuilder::fixed().translation(rv(anchor)));
                    (fixed, Some(fixed))
                }
            };
            let local = |w: &rp::PhysicsWorld, body: rp::RigidBodyHandle, p: Vec3| -> Vec3 {
                let rb = &w.bodies[body];
                gq(*rb.rotation()).inverse() * (p - gv(rb.translation()))
            };
            let local_axis = |w: &rp::PhysicsWorld, body: rp::RigidBodyHandle, v: Vec3| -> Vec3 { gq(*w.bodies[body].rotation()).inverse() * v };
            let (a1, a2) = (local(&self.w, a, anchor), local(&self.w, b2, anchor));
            let mut data: rp::GenericJoint = match j.kind {
                JointKind::Hinge => {
                    let ax1 = local_axis(&self.w, a, axis_world);
                    let ax2 = local_axis(&self.w, b2, axis_world);
                    let mut g = rp::RevoluteJointBuilder::new(rv(ax1)).local_anchor1(rv(a1)).local_anchor2(rv(a2)).build().data;
                    g.set_local_axis2(rv(ax2));
                    if j.limits[0] < j.limits[1] {
                        g.set_limits(rp::JointAxis::AngX, [j.limits[0].to_radians(), j.limits[1].to_radians()]);
                    }
                    g
                }
                JointKind::Ball => rp::SphericalJointBuilder::new().local_anchor1(rv(a1)).local_anchor2(rv(a2)).build().data,
                JointKind::Fixed => {
                    let mut g = rp::FixedJointBuilder::new().local_anchor1(rv(a1)).local_anchor2(rv(a2)).build().data;
                    // keep the two turned as they are now
                    let (r1, r2) = (gq(*self.w.bodies[a].rotation()), gq(*self.w.bodies[b2].rotation()));
                    g.set_local_frame2(pose(a2, r2.inverse() * r1));
                    g
                }
                JointKind::Spring => rp::SpringJointBuilder::new(j.length.max(0.0), j.stiffness.max(0.0), j.damping.max(0.0)).local_anchor1(rv(a1)).local_anchor2(rv(a2)).build().data,
                JointKind::Rope => rp::RopeJointBuilder::new(j.length.max(0.01)).local_anchor1(rv(a1)).local_anchor2(rv(a2)).build().data,
            };
            // held together at a point, the two usually overlap there: pushing each other apart
            // would fight the joint
            if matches!(j.kind, JointKind::Hinge | JointKind::Ball | JointKind::Fixed) {
                data.set_contacts_enabled(false);
            }
            let handle = self.w.impulse_joints.insert(a, b2, data, true);
            self.joints.insert(e.id, JointLink { handle, bodies: (a, b2), sig, anchor_body });
        }
        let gone: Vec<u64> = self.joints.keys().copied().filter(|id| !alive.contains(id)).collect();
        for id in gone {
            self.remove_joint(id);
        }
    }

    fn remove_joint(&mut self, id: u64) {
        if let Some(j) = self.joints.remove(&id) {
            self.w.impulse_joints.remove(j.handle, true);
            if let Some(b) = j.anchor_body {
                self.w.remove_body_with_colliders(b, true);
            }
        }
    }

    /// What is right under a character that stands: what it stood on already, or anything else.
    fn under(&self, p: &crate::scene::Physics, l: &Link) -> Option<u64> {
        let (shape, at) = (self.w.colliders.get(l.collider)?.shared_shape(), *self.w.bodies.get(l.body)?.position());
        let before = p.ground.and_then(|g| self.links.get(&g.id)).map(|l| l.body);
        let the_same = |_: rp::ColliderHandle, c: &rp::Collider| c.parent() == before;
        let any = rp::QueryFilter::default().exclude_rigid_body(l.body).exclude_sensors().groups(groups(p)).predicate(&no_piece);
        let options = rapier3d::parry::query::ShapeCastOptions { max_time_of_impact: 0.1, ..Default::default() };
        let look = |filter| self.w.query_pipeline_with_filter(filter).cast_shape(&at, RVec::new(0.0, -1.0, 0.0), &**shape, options);
        let (found, _) = before.filter(|_| p.grounded).and_then(|_| look(any.predicate(&the_same))).or_else(|| look(any)).filter(|_| p.grounded)?;
        self.w.colliders.get(found).map(|c| c.user_data as u64)
    }

    /// One step of a character: out of what was pushed into it, its own movement, and the one of what
    /// it stands on.
    fn walk(&mut self, scene: &mut Scene, id: u64, dt: f32, contacts: &mut Vec<Contact>) {
        let (body, collider) = (self.links[&id].body, self.links[&id].collider);
        let (Some(shape), Some(start)) = (self.w.colliders.get(collider).map(|c| c.shared_shape().clone()), self.w.bodies.get(body).map(|b| *b.position())) else { return };
        let (way, _) = ride(scene, id, dt);
        let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) else { return };
        let weight = if p.use_gravity { self.w.gravity.y } else { 0.0 };
        p.velocity.y += weight * dt;
        // (halfway between the speeds before and after: a jump is as high at any frame rate)
        let (speed, mean) = (p.velocity, p.velocity - Vec3::Y * weight * dt * 0.5);
        let standing = p.use_gravity && speed.y <= 0.0 && p.ground.is_some();
        let ground = p.ground.and_then(|g| self.links.get(&g.id)).map(|l| l.body);
        // (who fell is not in the way of who walks)
        let filter = rp::QueryFilter::default().exclude_rigid_body(body).exclude_sensors().groups(groups(p)).predicate(&no_piece);
        let mut me = Walker { world: self.w.query_pipeline_with_filter(filter), shape: &*shape, turned: start.rotation, at: gv(start.translation), hits: vec![] };
        // (loose things make way for it by themselves)
        me.world.filter.flags |= rp::QueryFilterFlags::EXCLUDE_DYNAMIC;
        me.free();
        me.world.filter = filter;
        let level = Vec3::new(1.0, 0.0, 1.0);
        let fixed = |c| self.w.colliders.get(c).and_then(|c| self.links.get(&(c.user_data as u64))).is_some_and(|l| !l.dynamic && !l.character);
        let grounded = if standing { me.walk(mean * level * dt, fixed) || me.fly(Vec3::Y * mean.y * dt) } else { me.fly(mean * dt) };
        // the ground is still where it was: both move in the step that comes after this
        let not_ground = |h: rp::ColliderHandle, c: &rp::Collider| c.parent() != ground && no_piece(h, c);
        me.world.filter = filter.predicate(&not_ground);
        me.go(way);
        let (at, hits) = (me.at, me.hits);
        if let Some(b) = self.w.bodies.get_mut(body) {
            b.set_next_kinematic_translation(rv(at));
        }
        // it weighs on loose things under it: a plank tips, a raft goes down
        if let Some(h) = hits.iter().rev().find(|h| h.is_ground()).filter(|_| grounded) {
            let mass = self.w.colliders.get(collider).map_or(0.0, |c| c.mass());
            if let Some(b) = self.w.colliders.get(h.what).and_then(|c| c.parent()).and_then(|b| self.w.bodies.get_mut(b)).filter(|b| b.is_dynamic()) {
                b.apply_impulse_at_point(rv(Vec3::Y * weight * dt * mass), rv(h.point), true);
            }
        }
        let mut left = speed;
        for h in &hits {
            let given = self.push(collider, speed + way / dt, h);
            if !h.is_ground() {
                // it keeps no speed against a wall, and as much as what it pushes has
                let n = upright(h.normal);
                left += n * (-left.dot(n) - given).max(0.0);
            }
            let Some(other) = self.w.colliders.get(h.what).map(|c| c.user_data as u64) else { continue };
            if !contacts.iter().any(|c| c.a == id && c.b == other) {
                contacts.push(Contact { a: id, b: other, normal: h.normal });
            }
        }
        if let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) {
            p.velocity = left;
            p.grounded = grounded;
            if grounded {
                p.velocity.y = 0.0;
                // standing still when nothing pushes it, as in the simple physics
                let k = (1.0 - p.friction * 6.0 * dt).clamp(0.0, 1.0);
                p.velocity.x *= k;
                p.velocity.z *= k;
            }
        }
    }

    /// A character pushes the loose things that it runs into: light ones at its own pace, heavy ones
    /// slowly. Gives the speed that they have along its way.
    fn push(&mut self, who: rp::ColliderHandle, speed: Vec3, hit: &Hit) -> f32 {
        let strength = self.w.colliders.get(who).map_or(1.0, |c| c.mass());
        let Some(b) = self.w.colliders.get(hit.what).and_then(|c| c.parent()).and_then(|b| self.w.bodies.get_mut(b)) else { return 0.0 };
        // (what it stands on, or bumps its head on, is not pushed)
        if !b.is_dynamic() || hit.normal.y.abs() > 0.6 {
            return 0.0;
        }
        // at the height of its middle, so that it slides instead of tipping over
        let n = Vec3::new(hit.normal.x, 0.0, hit.normal.z).normalize_or_zero();
        let at = rv(hit.point.with_y(b.center_of_mass().y));
        let (mine, its) = (-speed.dot(n), -gv(b.velocity_at_point(at)).dot(n));
        let more = (mine - its).max(0.0) * strength / (strength + b.mass());
        if more > 0.0 {
            b.apply_impulse_at_point(rv(-n * more * b.mass()), at, true);
        }
        its + more
    }

    /// The solid things that touch each other.
    fn touching(&self) -> Vec<Contact> {
        let entity = |c: rp::ColliderHandle| self.w.colliders.get(c).map(|c| c.user_data as u64);
        let mut out = vec![];
        for pair in self.w.narrow_phase.contact_pairs().filter(|p| p.has_any_active_contact()) {
            let (Some(e1), Some(e2)) = (entity(pair.collider1), entity(pair.collider2)) else { continue };
            // (not two pieces of who fell)
            if let Some(m) = pair.manifolds().iter().find(|m| !m.points.is_empty()).filter(|_| e1 != e2) {
                out.push(Contact { a: e2, b: e1, normal: gv(m.data.normal) });
            }
        }
        out
    }

    /// One step of the world. While someone falls, the long ones of a slow computer go in parts: its
    /// joints would give way, and it would end inside the ground. Returns what touched before the end.
    fn advance(&mut self, dt: f32) -> Vec<Contact> {
        let falling = self.dolls.values().any(|d| d.moves(&self.w));
        let parts = if falling { (dt * 50.0).ceil().max(1.0) as usize } else { 1 };
        // (what is moved from outside goes a part of the way each time)
        let moved = self.w.bodies.iter().filter(|(_, b)| parts > 1 && b.is_kinematic());
        let ways: Vec<_> = moved.map(|(h, b)| (h, *b.position(), *b.next_position())).filter(|(_, from, to)| from != to).collect();
        self.w.integration_parameters.dt = dt / parts as f32;
        let mut on_the_way = vec![];
        for k in 1..=parts {
            if k > 1 {
                on_the_way.extend(self.touching());
            }
            let t = k as f32 / parts as f32;
            for (body, from, to) in &ways {
                if let Some(b) = self.w.bodies.get_mut(*body) {
                    b.set_next_kinematic_position(pose(gv(from.translation).lerp(gv(to.translation), t), gq(from.rotation).slerp(gq(to.rotation), t)));
                }
            }
            for doll in self.dolls.values() {
                doll.stiffen(&mut self.w, dt / parts as f32);
            }
            self.w.step_with_events(&Pieces(&self.dolls, &self.links), &());
        }
        on_the_way
    }

    /// Advances the scene's physics by `dt` with Rapier. Returns the contacts, like
    /// `physics::step`.
    pub fn step(&mut self, scene: &mut Scene, dt: f32) -> Vec<Contact> {
        let dt = dt.clamp(1e-4, 1.0 / 20.0);
        for e in &mut scene.entities {
            if let Some(p) = &mut e.physics {
                p.grounded = false;
                // (who has no model any more, or a whole one again, gets its body back)
                p.fallen = false;
            }
            // (a copy of who fell, or another model in its place, stands)
            if let Some(m) = e.mesh.as_mut().filter(|m| m.anim.limp.is_some()) {
                if self.dolls.get(&e.id).is_none_or(|d| d.file != m.model) {
                    m.anim.limp = None;
                }
            }
        }
        for (id, doll) in &self.dolls {
            let limp = is_limp(scene, *id);
            if let Some(p) = scene.get_mut(doll.owner).and_then(|e| e.physics.as_mut()) {
                p.fallen |= limp;
            }
        }
        self.sync_for_query(scene);

        // characters: the controller moves them along the world, climbing steps
        let mut contacts: Vec<Contact> = vec![];
        let mut ids: Vec<u64> = self.links.iter().filter(|(_, l)| l.character).map(|(id, _)| *id).collect();
        ids.sort_unstable(); // the same order every run
        for id in ids {
            self.walk(scene, id, dt, &mut contacts);
        }

        let on_the_way = self.advance(dt);
        // everything the step moved is in its place in the search tree
        self.stale.clear();

        // write the simulation back into the scene
        let mut updates: Vec<(u64, Vec3, Quat, Vec3, Vec3, bool, bool)> = self
            .links
            .iter()
            .filter(|(_, l)| l.dynamic || l.character)
            .filter_map(|(id, l)| {
                let b = self.w.bodies.get(l.body)?;
                Some((*id, gv(b.translation()), gq(*b.rotation()), gv(b.linvel()), gv(b.angvel()), l.character, b.is_rotation_locked().iter().all(|x| *x)))
            })
            .collect();
        // parents before children: a child's place is written relative to where its parent went
        let depth = |id: u64| {
            let (mut n, mut up) = (0, scene.get(id).and_then(|e| e.parent));
            while let Some(p) = up.filter(|_| n < 64) {
                n += 1;
                up = scene.get(p).and_then(|e| e.parent);
            }
            n
        };
        updates.sort_by_cached_key(|u| (depth(u.0), u.0));
        for (id, middle, rot, v, w, character, locked) in updates {
            // a body that cannot turn keeps the rotation scripts give it
            let l = &self.links[&id];
            let rot_now = if locked || character { l.rot } else { rot };
            // the body sits at the middle of the collider, which turned with it
            let pos = middle - rot_now * (l.rot.inverse() * l.offset);
            scene.set_world_pose(id, pos, rot_now);
            if let Some(l) = self.links.get_mut(&id) {
                l.pos = pos;
                l.rot = rot_now;
            }
            if !character {
                if let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) {
                    p.velocity = v;
                    p.angular = if locked { Vec3::ZERO } else { w };
                }
            }
        }

        for (id, doll) in &mut self.dolls {
            doll.write(&self.w, scene, *id);
        }

        // contacts: touching pairs (normal from b towards a) and triggers
        let solid_end = contacts.len();
        contacts.extend(self.touching());
        let non_sensor_end = contacts.len();
        // standing on something solid (never on trigger sensors); characters know it by themselves
        let mut stands: HashMap<u64, u64> = self.links.iter().filter(|(_, l)| l.character).filter_map(|(id, l)| Some((*id, self.under(scene.get(*id)?.physics.as_ref()?, l)?))).collect();
        for c in &contacts[solid_end..non_sensor_end] {
            for (me, other, n) in [(c.a, c.b, c.normal), (c.b, c.a, -c.normal)] {
                if n.y > 0.6 && !self.links.get(&me).is_some_and(|l| l.character) {
                    let other_trigger = scene.get(other).and_then(|e| e.physics.as_ref()).map(|p| p.is_trigger).unwrap_or(false);
                    if !other_trigger {
                        if let Some(p) = scene.get_mut(me).and_then(|e| e.physics.as_mut()) {
                            if p.kind == BodyKind::Dynamic && !p.is_trigger {
                                p.grounded = true;
                                stands.entry(me).or_insert(other);
                            }
                        }
                    }
                }
            }
        }
        let movers: Vec<u64> = self.links.iter().filter(|(_, l)| l.dynamic || l.character).map(|(id, _)| *id).chain(self.dolls.values().map(|d| d.owner)).collect();
        for id in movers {
            stand(scene, id, stands.get(&id).copied());
        }
        for (c1, col1, c2, col2, touching) in self.w.intersection_pairs() {
            if !touching {
                continue;
            }
            let _ = (c1, c2);
            let (e1, e2) = (col1.user_data as u64, col2.user_data as u64);
            if self.dolls.values().any(|d| d.owner == e1 && d.holds(e2) || d.owner == e2 && d.holds(e1)) {
                continue;
            }
            let n = (gv(col1.position().translation) - gv(col2.position().translation)).normalize_or(Vec3::Y);
            contacts.push(Contact { a: e1, b: e2, normal: n });
        }
        contacts.extend(on_the_way);
        let mut seen = std::collections::HashSet::with_capacity(contacts.len());
        contacts.retain(|c| seen.insert((c.a.min(c.b), c.a.max(c.b))));
        contacts
    }

    /// BVH-accelerated raycast against all non-sensor Rapier colliders matching `mask`.
    pub fn raycast(
        &mut self,
        scene: &Scene,
        origin: Vec3,
        dir: Vec3,
        max: f32,
        ignore: Option<u64>,
        mask: u32,
    ) -> Option<(u64, f32, Vec3)> {
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO {
            return None;
        }
        self.sync_for_query(scene);
        let ray = rp::Ray::new(rv(origin), rv(d));
        let others = all_but(ignore);
        let qp = self.w.query_pipeline_with_filter(solid(mask).predicate(&others));
        let (handle, hit) = qp.cast_ray_and_get_normal(&ray, max, true)?;
        let id = self.w.colliders.get(handle)?.user_data as u64;
        Some((id, hit.time_of_impact, gv(hit.normal)))
    }

    /// BVH-accelerated multi-hit raycast (sorted nearest first) against Rapier colliders matching `mask`.
    pub fn raycast_all(
        &mut self,
        scene: &Scene,
        origin: Vec3,
        dir: Vec3,
        max: f32,
        ignore: Option<u64>,
        mask: u32,
    ) -> Vec<(u64, f32, Vec3)> {
        let d = dir.normalize_or_zero();
        if d == Vec3::ZERO {
            return vec![];
        }
        self.sync_for_query(scene);
        let ray = rp::Ray::new(rv(origin), rv(d));
        let others = all_but(ignore);
        let qp = self.w.query_pipeline_with_filter(solid(mask).predicate(&others));
        let mut hits = vec![];
        for (handle, _, hit) in qp.intersect_ray(ray, max, true) {
            if let Some(c) = self.w.colliders.get(handle) {
                hits.push((c.user_data as u64, hit.time_of_impact, gv(hit.normal)));
            }
        }
        hits.sort_by(|a, b| a.1.total_cmp(&b.1));
        // (each object once: who fell has many pieces)
        let mut seen = std::collections::HashSet::new();
        hits.retain(|h| seen.insert(h.0));
        hits
    }

    /// BVH-accelerated sphere overlap query against solid Rapier colliders matching `mask`.
    pub fn overlap_sphere(
        &mut self,
        scene: &Scene,
        center: Vec3,
        radius: f32,
        ignore: Option<u64>,
        mask: u32,
    ) -> Vec<u64> {
        self.sync_for_query(scene);
        let ball = rp::Ball::new(radius.max(0.001));
        let pos = pose(center, Quat::IDENTITY);
        let others = all_but(ignore);
        let qp = self.w.query_pipeline_with_filter(solid(mask).predicate(&others));
        let mut out = vec![];
        for (handle, _) in qp.intersect_shape(pos, &ball) {
            if let Some(c) = self.w.colliders.get(handle) {
                let id = c.user_data as u64;
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        out
    }

    /// Gives a push to a body: it goes as much faster as it is light.
    pub fn apply_impulse(&mut self, scene: &mut Scene, id: u64, impulse: Vec3) {
        self.sync_in(scene);
        let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) else { return };
        if let Some(doll) = self.dolls.values().find(|d| d.owner == id) {
            doll.add_speed(&mut self.w, impulse / doll.mass);
            p.velocity += impulse / doll.mass;
        } else if let Some(l) = self.links.get(&id) {
            let mass = self.w.colliders.get(l.collider).map_or(1.0, |c| c.mass());
            if l.character && mass > 0.0 {
                // (moved by the controller, that goes by the speed in the scene)
                p.velocity += impulse / mass;
            } else if let Some(b) = self.w.bodies.get_mut(l.body) {
                b.apply_impulse(rv(impulse), true);
                p.velocity = gv(b.linvel());
            }
        }
        if impulse.y > 0.05 {
            p.grounded = false;
        }
    }

    #[cfg(test)]
    pub fn doll(&self, model: u64) -> Option<&Doll> {
        self.dolls.get(&model)
    }

    #[cfg(test)]
    pub fn inside(&self) -> &rp::PhysicsWorld {
        &self.w
    }

    /// Makes all of who fell go faster (`false` if this one did not fall).
    pub fn speed_up(&mut self, id: u64, more: Vec3) -> bool {
        let doll = self.dolls.values().find(|d| d.owner == id);
        doll.inspect(|d| d.add_speed(&mut self.w, more)).is_some()
    }

    /// Makes a body spin.
    pub fn apply_torque_impulse(&mut self, scene: &mut Scene, id: u64, torque: Vec3) {
        self.sync_in(scene);
        let Some(p) = scene.get_mut(id).and_then(|e| e.physics.as_mut()) else { return };
        if let Some(doll) = self.dolls.values().find(|d| d.owner == id) {
            doll.spin(&mut self.w, torque);
        } else if let Some(b) = self.links.get(&id).and_then(|l| self.w.bodies.get_mut(l.body)) {
            b.apply_torque_impulse(rv(torque), true);
            p.angular = gv(b.angvel());
        }
    }

    /// Lets a rigged model fall like a rag doll from the pose it is in, thrown at a speed; the body
    /// that moves it (its own, or the first one up the tree) goes along. `false` if it has no bones.
    pub fn fall(&mut self, scene: &mut Scene, model: u64, project: &std::path::Path, throw: Vec3) -> bool {
        self.sync_in(scene);
        if let Some(doll) = self.dolls.get(&model) {
            doll.add_speed(&mut self.w, throw);
            return true;
        }
        let Some(mesh) = scene.get(model).and_then(|e| e.mesh.as_ref()).filter(|_| scene.is_visible(model)) else { return false };
        let Some(rig) = mesh.model.as_ref().and_then(|rel| crate::ragdoll::rig(&project.join(rel))) else { return false };
        let up = std::iter::successors(Some(model), |id| scene.get(*id).and_then(|e| e.parent)).take(64);
        let owner = up.into_iter().find(|id| scene.get(*id).is_some_and(|e| e.physics.is_some() || e.agent.is_some())).unwrap_or(model);
        // the pose of now, with the feet on the ground, and the one of a moment before
        let inside = scene.subtree(owner);
        let world = scene.world_matrix(model);
        let around = |_: rp::ColliderHandle, c: &rp::Collider| no_piece(rp::ColliderHandle::invalid(), c) && !inside.contains(&(c.user_data as u64));
        let below = self.w.query_pipeline_with_filter(solid(u32::MAX).predicate(&around));
        let ground = |from: Vec3, max: f32| below.cast_ray(&rp::Ray::new(rv(from), rv(Vec3::NEG_Y)), max, true).map(|(_, d)| from.y - d);
        let world = crate::pose::World { world, ground: &ground };
        let dt = 1.0 / 60.0;
        let mut earlier = mesh.clone();
        earlier.anim.time -= dt * earlier.anim_speed;
        earlier.anim.prev_time -= dt * earlier.anim.prev_speed;
        earlier.layers.iter_mut().for_each(|l| l.time -= dt * l.speed);
        let (now, before) = (crate::pose::globals(&rig.skeleton, mesh, Some(&world)), crate::pose::globals(&rig.skeleton, &earlier, Some(&world)));
        let body = scene.get(owner).and_then(|e| e.physics.as_ref());
        let moves = body.filter(|p| p.kind == BodyKind::Dynamic);
        // (it weighs as much as before)
        let mass = moves.and_then(|_| self.links.get(&owner)).and_then(|l| self.w.colliders.get(l.collider)).map(|c| c.mass()).filter(|m| *m > 0.0);
        let groups = body.map_or(rp::InteractionGroups::new(rp::Group::GROUP_1, rp::Group::ALL, rp::InteractionTestMode::And), groups);
        self.falls += 1;
        // (its speed is the one over what it stands on)
        let speed = moves.map_or(Vec3::ZERO, |p| p.velocity + p.ground.and_then(|g| g.speed).unwrap_or_default());
        let fall = Fall { model, owner, rig, now, before, dt, speed, throw, mass, groups, scene };
        let Some(mut doll) = Doll::new(&mut self.w, self.falls, fall) else { return false };
        self.remove(owner);
        self.stale.extend(doll.bodies());
        doll.write(&self.w, scene, model);
        self.dolls.insert(model, doll);
        if let Some(e) = scene.get_mut(owner) {
            if let Some(p) = &mut e.physics {
                p.fallen = true;
                p.ground = None;
            }
            if let Some(a) = &mut e.agent {
                a.state = Default::default();
            }
        }
        true
    }

    /// Who fell stands as before, when the game goes on with the other physics.
    pub fn leave(self, scene: &mut Scene) {
        for (id, doll) in &self.dolls {
            if let Some(m) = scene.get_mut(*id).and_then(|e| e.mesh.as_mut()) {
                m.anim.limp = None;
            }
            if let Some(p) = scene.get_mut(doll.owner).and_then(|e| e.physics.as_mut()) {
                p.fallen = false;
            }
        }
    }

    /// Who fell gets up where it lies: its body stands on the ground there, and the model goes from
    /// the pose it lies in to its clips.
    pub fn rise(&mut self, scene: &mut Scene, model: u64) {
        self.sync_in(scene);
        let Some(doll) = self.dolls.remove(&model) else { return };
        doll.rise(&self.w, scene, model);
        doll.remove(&mut self.w);
    }
}

/// The two triangles of every cell of a terrain and the faces of the trunks on it, in the
/// terrain's space.
fn terrain_triangles(t: &crate::terrain::Heightfield) -> Vec<[Vec3; 3]> {
    let (cols, rows) = (t.cols, t.rows);
    let dx = t.size.x / (cols - 1) as f32;
    let dz = t.size.y / (rows - 1) as f32;
    let at = |c: usize, r: usize| Vec3::new(-t.size.x * 0.5 + c as f32 * dx, t.heights[r * cols + c], -t.size.y * 0.5 + r as f32 * dz);
    let mut out = Vec::with_capacity((cols - 1) * (rows - 1) * 2);
    for r in 0..rows - 1 {
        for c in 0..cols - 1 {
            let (a, b, cc, d) = (at(c, r), at(c + 1, r), at(c, r + 1), at(c + 1, r + 1));
            out.push([a, cc, b]);
            out.push([b, cc, d]);
        }
    }
    out.extend(t.trunks.all.iter().flat_map(|t| t.triangles()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Joint, Physics, Scene, Shape};

    fn rapier_scene() -> Scene {
        let mut s = Scene::default_scene(); // a static ground with its top at y = 0
        s.physics_engine = crate::scene::PhysicsEngine::Rapier;
        s
    }

    fn body(s: &mut Scene, shape: Shape, pos: Vec3, kind: BodyKind) -> u64 {
        let id = s.add_mesh(shape);
        let e = s.get_mut(id).unwrap();
        e.position = pos;
        let col = if shape == Shape::Sphere { ColliderShape::Sphere } else { ColliderShape::Box };
        e.physics = Some(Physics::new(kind, col));
        id
    }

    #[test]
    fn shapes_made_ahead_are_the_ones_that_are_used() {
        // a ramp and a copy of it, twice as big, in a scene that is put turned and bigger in another
        let mut part = Scene::empty();
        let ramp = std::sync::Arc::new(vec![[Vec3::ZERO, Vec3::Z, Vec3::new(1.0, 1.0, 0.0)], [Vec3::new(1.0, 1.0, 0.0), Vec3::Z, Vec3::ONE]]);
        for scale in [1.0, 2.0, 1.0] {
            let id = part.add_mesh(Shape::Cube);
            let e = part.get_mut(id).unwrap();
            (e.position, e.rotation, e.scale) = (Vec3::X * scale * 4.0, Vec3::Y * 40.0 * scale, Vec3::splat(scale));
            e.physics = Some(Physics { mesh: Some(ramp.clone()), ..Physics::new(BodyKind::Static, ColliderShape::Mesh) });
        }
        let place = glam::Mat4::from_scale_rotation_translation(Vec3::splat(3.0), Quat::from_rotation_y(0.7), Vec3::new(20.0, 1.0, -8.0));
        let solids = Solid::of_scene(&part, place);
        assert_eq!(solids.len(), 2, "one for each size");
        let made: Vec<_> = solids.iter().map(|s| s.shape.clone()).collect();

        let mut s = rapier_scene();
        let came = crate::areas::put(&mut s, part.clone(), place);
        let mut w = RapierWorld::default();
        w.know(solids);
        w.step(&mut s, 1.0 / 60.0);
        let used: Vec<_> = came.members.iter().map(|id| w.w.colliders.get(w.links[id].collider).unwrap().shared_shape().clone()).collect();
        assert_eq!(used.len(), 3);
        assert!(used.iter().all(|u| made.iter().any(|m| std::sync::Arc::ptr_eq(&m.0, &u.0))), "none was made again");
        // they are where they should be
        let from = place.transform_point3(part.world_matrix(part.entities[0].id).transform_point3(Vec3::splat(0.5)) + Vec3::Y);
        assert!(w.raycast(&s, from, Vec3::NEG_Y, 10.0, None, u32::MAX).is_some_and(|h| (h.1 - 3.0).abs() < 0.05));
        // gone with what used them
        drop((made, used));
        crate::areas::take_away(&mut s, &came);
        w.tidy();
        w.step(&mut s, 1.0 / 60.0);
        assert!(w.meshes.is_empty());
    }

    #[test]
    fn a_stack_of_boxes_stays_up() {
        let mut s = rapier_scene();
        let mut stack = vec![];
        for i in 0..8 {
            let id = body(&mut s, Shape::Cube, Vec3::new(4.0, 0.5 + i as f32 * 1.001, 0.0), BodyKind::Dynamic);
            s.get_mut(id).unwrap().physics.as_mut().unwrap().can_rotate = true;
            stack.push(id);
        }
        let mut w = RapierWorld::default();
        for _ in 0..(60 * 6) {
            w.step(&mut s, 1.0 / 60.0);
        }
        for (i, id) in stack.iter().enumerate() {
            let p = s.get(*id).unwrap().position;
            assert!((p.x - 4.0).abs() < 0.1 && (p.y - (0.5 + i as f32)).abs() < 0.1, "box {i} moved to {p}");
        }
    }

    #[test]
    fn a_door_on_a_hinge_swings_and_stops_at_its_limit() {
        let mut s = rapier_scene();
        let door = body(&mut s, Shape::Cube, Vec3::new(0.0, 1.2, 0.0), BodyKind::Dynamic);
        {
            let e = s.get_mut(door).unwrap();
            e.scale = Vec3::new(1.0, 2.0, 0.1);
            let p = e.physics.as_mut().unwrap();
            p.can_rotate = true;
            p.use_gravity = false;
            let mut j = Joint::new(JointKind::Hinge);
            j.anchor = [-0.5, 0.0, 0.0]; // the left edge, in the door's space
            j.limits = [-90.0, 90.0];
            p.joint = Some(j);
            p.velocity = Vec3::new(0.0, 0.0, -3.0); // pushed at its middle
        }
        let mut w = RapierWorld::default();
        for _ in 0..120 {
            w.step(&mut s, 1.0 / 60.0);
        }
        let e = s.get(door).unwrap();
        // the hinge stayed where it was and the door turned about it
        let hinge = s.world_matrix(door).transform_point3(Vec3::new(-0.5, 0.0, 0.0));
        assert!(hinge.distance(Vec3::new(-0.5, 1.2, 0.0)) < 0.05, "hinge at {hinge}");
        let turned = e.rotation_quat().angle_between(Quat::IDENTITY).to_degrees();
        assert!(turned > 20.0 && turned < 92.0, "turned {turned} degrees");
    }

    #[test]
    fn fast_bodies_with_ccd_do_not_pass_through_thin_walls() {
        let mut s = rapier_scene();
        let wall = body(&mut s, Shape::Cube, Vec3::new(5.0, 2.0, 0.0), BodyKind::Static);
        s.get_mut(wall).unwrap().scale = Vec3::new(0.05, 4.0, 4.0);
        let mut shots = vec![];
        for ccd in [false, true] {
            let id = body(&mut s, Shape::Sphere, Vec3::new(0.0, 2.0, if ccd { 1.0 } else { -1.0 }), BodyKind::Dynamic);
            let e = s.get_mut(id).unwrap();
            e.scale = Vec3::splat(0.1);
            let p = e.physics.as_mut().unwrap();
            p.use_gravity = false;
            p.ccd = ccd;
            p.velocity = Vec3::new(400.0, 0.0, 0.0);
            shots.push(id);
        }
        let mut w = RapierWorld::default();
        for _ in 0..30 {
            w.step(&mut s, 1.0 / 60.0);
        }
        let with = s.get(shots[1]).unwrap().position.x;
        assert!(with < 5.0, "with CCD it stops at the wall: {with}");
    }

    #[test]
    fn the_character_controller_climbs_steps_and_layers_filter_collisions() {
        let mut s = rapier_scene();
        // a step 0.3 m high, then a wall that only blocks layer 0
        let step = body(&mut s, Shape::Cube, Vec3::new(3.0, 0.15, 0.0), BodyKind::Static);
        s.get_mut(step).unwrap().scale = Vec3::new(2.0, 0.3, 4.0);
        let ghost_wall = body(&mut s, Shape::Cube, Vec3::new(6.0, 1.0, 0.0), BodyKind::Static);
        {
            let e = s.get_mut(ghost_wall).unwrap();
            e.scale = Vec3::new(0.2, 2.0, 4.0);
            e.physics.as_mut().unwrap().mask = 1; // collides with layer 0 only
        }
        let hero = body(&mut s, Shape::Cube, Vec3::new(0.0, 0.95, 0.0), BodyKind::Dynamic);
        {
            let e = s.get_mut(hero).unwrap();
            e.scale = Vec3::new(0.6, 1.8, 0.6);
            let p = e.physics.as_mut().unwrap();
            p.character = true;
            p.layer = 2;
        }
        let mut w = RapierWorld::default();
        let mut on_step = false;
        for i in 0..(60 * 4) {
            if let Some(p) = s.get_mut(hero).and_then(|e| e.physics.as_mut()) {
                p.velocity.x = 2.5;
                p.velocity.z = 0.0;
            }
            w.step(&mut s, 1.0 / 60.0);
            let pos = s.get(hero).unwrap().position;
            if (2.5..3.5).contains(&pos.x) && i > 10 {
                on_step |= pos.y > 1.15 && s.get(hero).unwrap().physics.as_ref().unwrap().grounded;
            }
        }
        assert!(on_step, "climbed onto the step and stood on it");
        let pos = s.get(hero).unwrap().position;
        assert!(pos.x > 7.0, "walked through the wall of another layer: {pos}");
    }

    #[test]
    fn triggers_never_set_grounded_and_bvh_queries_work() {
        let mut s = Scene::empty();
        s.physics_engine = crate::scene::PhysicsEngine::Rapier;
        // A trigger volume at y = 0 (not solid!)
        let trig = body(&mut s, Shape::Cube, Vec3::new(0.0, 0.0, 0.0), BodyKind::Static);
        s.get_mut(trig).unwrap().scale = Vec3::new(10.0, 1.0, 10.0);
        s.get_mut(trig).unwrap().physics.as_mut().unwrap().is_trigger = true;
        // Dynamic ball overlapping the trigger in midair
        let ball = body(&mut s, Shape::Sphere, Vec3::new(0.0, 0.4, 0.0), BodyKind::Dynamic);
        s.get_mut(ball).unwrap().physics.as_mut().unwrap().use_gravity = false;
        // Two solid targets on layers 0 and 1 along +X
        let t1 = body(&mut s, Shape::Cube, Vec3::new(5.0, 0.4, 0.0), BodyKind::Static);
        s.get_mut(t1).unwrap().physics.as_mut().unwrap().layer = 0;
        let t2 = body(&mut s, Shape::Cube, Vec3::new(9.0, 0.4, 0.0), BodyKind::Static);
        s.get_mut(t2).unwrap().physics.as_mut().unwrap().layer = 1;

        let mut w = RapierWorld::default();
        w.step(&mut s, 1.0 / 60.0);
        assert!(
            !s.get(ball).unwrap().physics.as_ref().unwrap().grounded,
            "overlapping a trigger sensor must not set grounded = true"
        );

        // BVH raycast & raycast_all respect layers and ignore-id
        let hit = w.raycast(&s, Vec3::new(0.0, 0.4, 0.0), Vec3::X, 20.0, Some(ball), u32::MAX);
        assert_eq!(hit.map(|h| h.0), Some(t1));
        let layer1_only = w.raycast(&s, Vec3::new(0.0, 0.4, 0.0), Vec3::X, 20.0, Some(ball), 1 << 1);
        assert_eq!(layer1_only.map(|h| h.0), Some(t2));
        let all = w.raycast_all(&s, Vec3::new(0.0, 0.4, 0.0), Vec3::X, 20.0, Some(ball), u32::MAX);
        let ids: Vec<u64> = all.iter().map(|h| h.0).collect();
        assert_eq!(ids, vec![t1, t2]);

        // BVH overlap_sphere skips triggers and respects layer masks
        let near = w.overlap_sphere(&s, Vec3::new(5.0, 0.4, 0.0), 1.5, None, u32::MAX);
        assert!(near.contains(&t1) && !near.contains(&trig) && !near.contains(&t2));

        // apply_impulse accelerates the dynamic ball and stays synced into `step`
        w.apply_impulse(&mut s, ball, Vec3::new(10.0, 0.0, 0.0));
        w.step(&mut s, 1.0 / 60.0);
        assert!(s.get(ball).unwrap().physics.as_ref().unwrap().velocity.x > 5.0);
    }

    #[test]
    fn asking_with_a_ray_never_freezes_new_or_sleeping_bodies() {
        let mut s = rapier_scene();
        let mut w = RapierWorld::default();
        w.step(&mut s, 1.0 / 60.0);
        // a box appears and a script casts a ray before the next step
        let id = body(&mut s, Shape::Cube, Vec3::new(3.0, 5.0, 0.0), BodyKind::Dynamic);
        let hit = w.raycast(&s, Vec3::new(3.0, 9.0, 0.0), Vec3::NEG_Y, 50.0, None, u32::MAX);
        assert_eq!(hit.map(|h| h.0), Some(id), "the new box is already seen by rays");
        for _ in 0..60 * 4 {
            w.step(&mut s, 1.0 / 60.0);
        }
        let y = s.get(id).unwrap().position.y;
        assert!((y - 0.5).abs() < 0.1, "the box fell to the ground: {y}");
        // asleep by now: a kick from a script wakes it, with other things moving and rays cast
        s.get_mut(id).unwrap().physics.as_mut().unwrap().velocity = Vec3::new(0.0, 6.0, 0.0);
        body(&mut s, Shape::Cube, Vec3::new(-6.0, 5.0, 0.0), BodyKind::Dynamic);
        w.raycast(&s, Vec3::new(9.0, 9.0, 0.0), Vec3::NEG_Y, 50.0, None, u32::MAX);
        for _ in 0..15 {
            w.step(&mut s, 1.0 / 60.0);
        }
        let y = s.get(id).unwrap().position.y;
        assert!(y > 1.0, "the box jumped: {y}");
        // a body moved by a script is where rays say it is, in the same frame
        s.get_mut(id).unwrap().position = Vec3::new(8.0, 3.0, 8.0);
        let hit = w.raycast(&s, Vec3::new(8.0, 9.0, 8.0), Vec3::NEG_Y, 50.0, None, u32::MAX);
        assert_eq!(hit.map(|h| h.0), Some(id));
        // and a removed one is gone from them
        s.remove(id);
        let hit = w.raycast(&s, Vec3::new(8.0, 9.0, 8.0), Vec3::NEG_Y, 50.0, None, u32::MAX);
        assert_ne!(hit.map(|h| h.0), Some(id));
    }

    #[test]
    fn a_character_hits_its_head_and_comes_back_down() {
        let mut s = rapier_scene();
        let hero = body(&mut s, Shape::Capsule, Vec3::new(0.0, 1.0, 0.0), BodyKind::Dynamic);
        s.get_mut(hero).unwrap().physics.as_mut().unwrap().character = true;
        let roof = body(&mut s, Shape::Cube, Vec3::new(0.0, 3.0, 0.0), BodyKind::Static);
        s.get_mut(roof).unwrap().scale = Vec3::new(6.0, 0.5, 6.0);
        let mut w = RapierWorld::default();
        for _ in 0..20 {
            w.step(&mut s, 1.0 / 60.0);
        }
        s.get_mut(hero).unwrap().physics.as_mut().unwrap().velocity.y = 12.0;
        let mut air = 0;
        for _ in 0..90 {
            w.step(&mut s, 1.0 / 60.0);
            if !s.get(hero).unwrap().physics.as_ref().unwrap().grounded {
                air += 1;
            }
        }
        assert!(air < 45, "stuck to the ceiling: {air} frames in the air");
    }

    #[test]
    fn off_centre_bodies_turn_about_their_own_middle() {
        // a model whose centre is away from its origin
        let mut s = rapier_scene();
        s.gravity = 0.0;
        let id = body(&mut s, Shape::Cube, Vec3::new(0.0, 5.0, 0.0), BodyKind::Dynamic);
        {
            let e = s.get_mut(id).unwrap();
            let m = e.mesh.as_mut().unwrap();
            m.model = Some("models/any.obj".into());
            m.model_bounds = Some(([2.0, 0.0, 0.0], [0.5, 0.5, 0.5]));
            let p = e.physics.as_mut().unwrap();
            p.can_rotate = true;
            p.angular = Vec3::new(0.0, 6.0, 0.0);
        }
        let middle = |s: &Scene| s.world_matrix(id).transform_point3(Vec3::new(2.0, 0.0, 0.0));
        let start = middle(&s);
        let mut w = RapierWorld::default();
        for _ in 0..60 {
            w.step(&mut s, 1.0 / 60.0);
        }
        assert!(middle(&s).distance(start) < 0.05, "the middle went from {start} to {}", middle(&s));
    }

    /// Flat ground, 40 m a side, with trunks of 0.4 m x 3 m standing at some places.
    fn grove(engine: crate::scene::PhysicsEngine, feet: &[Vec3]) -> Scene {
        use crate::plants::{Sowing, Trunk, Trunks};
        let mut s = Scene::empty();
        s.physics_engine = engine;
        let mut trunks = Trunks::new(&[], &Sowing { kinds: vec![], cells: vec![] });
        feet.iter().for_each(|foot| trunks.add(Trunk { foot: *foot, radius: 0.4, tall: 3.0 }));
        let field = crate::terrain::Heightfield { cols: 41, rows: 41, size: glam::Vec2::splat(40.0), heights: vec![0.0; 41 * 41], trunks };
        let ground = s.add_empty("Terrain");
        let e = s.get_mut(ground).unwrap();
        e.position.y = -1.0;
        e.physics = Some(Physics { terrain: Some(std::sync::Arc::new(field)), ..Physics::new(BodyKind::Static, ColliderShape::Mesh) });
        s
    }

    #[test]
    fn trunks_stop_what_runs_into_them_in_both_engines() {
        for engine in [crate::scene::PhysicsEngine::Classic, crate::scene::PhysicsEngine::Rapier] {
            let mut s = grove(engine, &[Vec3::new(3.0, 0.0, 0.0), Vec3::new(-5.0, 0.0, 5.0)]);
            let ball = body(&mut s, Shape::Sphere, Vec3::new(0.0, -0.5, 0.0), BodyKind::Dynamic);
            let crate_ = body(&mut s, Shape::Cube, Vec3::new(-5.0, -0.5, 1.0), BodyKind::Dynamic);
            // one that lands on top of a trunk, and one that nothing stops
            let above = body(&mut s, Shape::Cube, Vec3::new(-5.0, 3.5, 5.0), BodyKind::Dynamic);
            let free = body(&mut s, Shape::Sphere, Vec3::new(0.0, -0.5, -3.0), BodyKind::Dynamic);
            let mut w = RapierWorld::default();
            for _ in 0..90 {
                for (id, v) in [(ball, Vec3::X), (free, Vec3::X), (crate_, Vec3::Z)] {
                    let p = s.get_mut(id).unwrap().physics.as_mut().unwrap();
                    p.velocity = v * 4.0 + Vec3::Y * p.velocity.y;
                }
                match engine {
                    crate::scene::PhysicsEngine::Rapier => drop(w.step(&mut s, 1.0 / 60.0)),
                    crate::scene::PhysicsEngine::Classic => drop(crate::physics::step(&mut s, 1.0 / 60.0)),
                }
            }
            let at = |id: u64| s.get(id).unwrap().position;
            assert!((at(ball).x - 2.1).abs() < 0.12 && at(ball).z.abs() < 0.3, "{engine:?}: the ball stops at the trunk: {}", at(ball));
            assert!((at(crate_).z - 4.1).abs() < 0.12, "{engine:?}: and the crate: {}", at(crate_));
            assert!((at(above).y - 2.5).abs() < 0.05, "{engine:?}: what falls on a trunk stays there: {}", at(above));
            assert!(at(free).x > 5.0 && (at(free).y + 0.5).abs() < 0.05, "{engine:?}: the way beside it is free: {}", at(free));
            // from the side, and over it
            let ray = |s: &Scene, w: &mut RapierWorld, y: f32| match engine {
                crate::scene::PhysicsEngine::Rapier => w.raycast(s, Vec3::new(10.0, y, 0.0), Vec3::NEG_X, 7.5, None, u32::MAX),
                crate::scene::PhysicsEngine::Classic => crate::physics::raycast(s, Vec3::new(10.0, y, 0.0), Vec3::NEG_X, 7.5, None),
            };
            let hit = ray(&s, &mut w, 0.0).unwrap();
            assert!((hit.1 - 6.6).abs() < 0.03 && hit.2.x > 0.9, "{engine:?}: {hit:?}");
            assert!(ray(&s, &mut w, 2.5).is_none());
        }
    }

    #[test]
    fn no_one_is_sent_through_a_trunk() {
        let s = grove(crate::scene::PhysicsEngine::Classic, &[Vec3::new(3.0, 0.0, 0.0)]);
        let nav = crate::navmesh::NavMesh::bake(&s, &Default::default());
        assert!(nav.points(Vec3::ZERO, 100.0).all(|p| glam::Vec2::new(p.x - 3.0, p.z).length() > 0.4 && (p.y + 1.0).abs() < 0.01));
        assert!(nav.points(Vec3::ZERO, 100.0).any(|p| glam::Vec2::new(p.x - 3.0, p.z).length() < 1.6), "beside it there is a way");
        let path = nav.find_path(Vec3::new(0.0, -1.0, 0.0), Vec3::new(6.0, -1.0, 0.0)).unwrap();
        assert!(path.len() > 2 || path.iter().any(|p| p.z.abs() > 0.5), "{path:?}");
    }
}
