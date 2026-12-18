//! Head-mounted display state.
//!
//! Poses are in the frontend's tracking space: meters and seconds,
//! right-handed, Y up. Orientations are `[x, y, z, w]` quaternions that
//! rotate from the posed thing's space into tracking space.

use std::ffi::CStr;
use std::ops::Index;

use enumflags2::{BitFlags, bitflags};

use crate::raw;

/// The space head-tracked poses are in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VrReferenceSpace {
    /// Seated: the origin is the head at session start or the last recenter.
    #[default]
    Local,
    /// Standing: the origin is on the floor. `Local` where the runtime has
    /// no stage.
    Stage,
}

impl VrReferenceSpace {
    pub(crate) const fn as_raw(self) -> raw::retro_vr_reference_space {
        match self {
            Self::Local => raw::retro_vr_reference_space::Local,
            Self::Stage => raw::retro_vr_reference_space::Stage,
        }
    }
}

/// Something that happened before this frame.
#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VrFrameEvent {
    /// The user or the runtime recentered, the runtime moved the stage, or
    /// a new headset session started. `Local` poses have a new origin: take
    /// any kept reference pose again.
    Recentered = raw::RETRO_VR_FRAME_RECENTERED,
    /// The eye size changed: send the video views again.
    TargetResized = raw::RETRO_VR_FRAME_TARGET_RESIZED,
}

pub type VrFrameEvents = BitFlags<VrFrameEvent>;

/// Tangents of the half-angles from an eye's forward axis to each frustum
/// edge. All are positive, and the frustum is usually asymmetric.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VrFov {
    pub left: f32,
    pub right: f32,
    pub up: f32,
    pub down: f32,
}

/// One eye's pose and field of view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VrEyeState {
    /// In meters.
    pub position: [f32; 3],
    /// The eye-to-tracking-space rotation, not the view rotation.
    pub orientation: [f32; 4],
    /// The field of view the frontend submits this frame's layer with.
    pub fov: VrFov,
}

impl VrEyeState {
    fn from_raw(eye: &raw::retro_vr_eye_state) -> Self {
        let [left, right, up, down] = eye.fov_tan;
        Self {
            position: eye.position,
            orientation: eye.orientation,
            fov: VrFov {
                left,
                right,
                up,
                down,
            },
        }
    }
}

/// Both eyes as the frontend sampled them before this `run`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VrFrameState {
    pub left: VrEyeState,
    pub right: VrEyeState,
    pub events: VrFrameEvents,
}

impl VrFrameState {
    pub(crate) fn from_raw(state: &raw::retro_vr_frame_state) -> Self {
        let [left, right] = &state.eyes;
        Self {
            left: VrEyeState::from_raw(left),
            right: VrEyeState::from_raw(right),
            events: VrFrameEvents::from_bits_truncate(state.flags),
        }
    }
}

/// The head as the frontend sampled it before this `run`. A part is `None`
/// while the frontend has no value for it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VrHeadPose {
    /// In meters.
    pub position: Option<[f32; 3]>,
    pub orientation: Option<[f32; 4]>,
    /// In meters per second.
    pub linear_velocity: Option<[f32; 3]>,
    /// The rotation axis scaled by radians per second.
    pub angular_velocity: Option<[f32; 3]>,
}

impl VrHeadPose {
    pub(crate) fn from_raw(pose: &raw::retro_vr_head_pose) -> Self {
        let has = |flag: u32| pose.flags & flag != 0;
        let velocity = has(raw::RETRO_VR_HEAD_POSE_VELOCITY_VALID);
        Self {
            position: has(raw::RETRO_VR_HEAD_POSE_POSITION_VALID).then_some(pose.position),
            orientation: has(raw::RETRO_VR_HEAD_POSE_ORIENTATION_VALID).then_some(pose.orientation),
            linear_velocity: velocity.then_some(pose.linear_velocity),
            angular_velocity: velocity.then_some(pose.angular_velocity),
        }
    }
}

/// A pose and its motion. A part is `None` while the frontend has no value
/// for it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VrPose {
    /// In meters.
    pub position: Option<[f32; 3]>,
    pub orientation: Option<[f32; 4]>,
    /// The origin's velocity, in meters per second.
    pub linear_velocity: Option<[f32; 3]>,
    /// The rotation axis scaled by radians per second.
    pub angular_velocity: Option<[f32; 3]>,
    /// The position is measured now, not estimated, as for a controller
    /// that left the headset cameras' view a moment ago.
    pub position_tracked: bool,
    /// The orientation is measured now, not estimated.
    pub orientation_tracked: bool,
}

impl VrPose {
    fn from_raw(pose: &raw::retro_vr_pose) -> Self {
        let has = |flag: u32| pose.flags & flag != 0;
        let position = has(raw::RETRO_VR_POSE_POSITION_VALID).then_some(pose.position);
        let orientation = has(raw::RETRO_VR_POSE_ORIENTATION_VALID).then_some(pose.orientation);
        Self {
            position,
            orientation,
            linear_velocity: has(raw::RETRO_VR_POSE_LINEAR_VELOCITY_VALID)
                .then_some(pose.linear_velocity),
            angular_velocity: has(raw::RETRO_VR_POSE_ANGULAR_VELOCITY_VALID)
                .then_some(pose.angular_velocity),
            position_tracked: position.is_some() && has(raw::RETRO_VR_POSE_POSITION_TRACKED),
            orientation_tracked: orientation.is_some()
                && has(raw::RETRO_VR_POSE_ORIENTATION_TRACKED),
        }
    }
}

/// A hand joint, in `XR_EXT_hand_tracking` order. Each joint's -Z points
/// along its bone toward the fingertip, and its +Y out of the back of the
/// hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VrHandJoint {
    /// The centre of the middle finger's metacarpal.
    Palm,
    Wrist,
    ThumbMetacarpal,
    ThumbProximal,
    ThumbDistal,
    ThumbTip,
    IndexMetacarpal,
    IndexProximal,
    IndexIntermediate,
    IndexDistal,
    IndexTip,
    MiddleMetacarpal,
    MiddleProximal,
    MiddleIntermediate,
    MiddleDistal,
    MiddleTip,
    RingMetacarpal,
    RingProximal,
    RingIntermediate,
    RingDistal,
    RingTip,
    LittleMetacarpal,
    LittleProximal,
    LittleIntermediate,
    LittleDistal,
    LittleTip,
}

impl VrHandJoint {
    pub const COUNT: usize = raw::RETRO_VR_HAND_JOINT_COUNT;

    /// Every joint, in order.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Palm,
        Self::Wrist,
        Self::ThumbMetacarpal,
        Self::ThumbProximal,
        Self::ThumbDistal,
        Self::ThumbTip,
        Self::IndexMetacarpal,
        Self::IndexProximal,
        Self::IndexIntermediate,
        Self::IndexDistal,
        Self::IndexTip,
        Self::MiddleMetacarpal,
        Self::MiddleProximal,
        Self::MiddleIntermediate,
        Self::MiddleDistal,
        Self::MiddleTip,
        Self::RingMetacarpal,
        Self::RingProximal,
        Self::RingIntermediate,
        Self::RingDistal,
        Self::RingTip,
        Self::LittleMetacarpal,
        Self::LittleProximal,
        Self::LittleIntermediate,
        Self::LittleDistal,
        Self::LittleTip,
    ];
}

/// One joint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VrHandJointState {
    pub pose: VrPose,
    /// The distance from the joint to the skin, in meters.
    pub radius: Option<f32>,
}

/// Where a hand's joints come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VrHandJointSource {
    /// The headset sees the bare hand.
    Optical,
    /// Estimated from a held controller's grip and touch sensors.
    Controller,
}

/// A hand's joints. Index it with a [`VrHandJoint`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VrHandJoints {
    /// `None` when the frontend does not say.
    pub source: Option<VrHandJointSource>,
    joints: [VrHandJointState; VrHandJoint::COUNT],
}

impl VrHandJoints {
    fn from_raw(hand: &raw::retro_vr_hand_state) -> Self {
        let optical = hand.flags & raw::RETRO_VR_HAND_JOINTS_OPTICAL != 0;
        let controller = hand.flags & raw::RETRO_VR_HAND_JOINTS_CONTROLLER != 0;
        Self {
            source: match (optical, controller) {
                (true, false) => Some(VrHandJointSource::Optical),
                (false, true) => Some(VrHandJointSource::Controller),
                _ => None,
            },
            joints: hand.joints.map(|joint| VrHandJointState {
                pose: VrPose::from_raw(&joint.pose),
                radius: (joint.radius != 0.0).then_some(joint.radius),
            }),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (VrHandJoint, &VrHandJointState)> {
        VrHandJoint::ALL.into_iter().zip(&self.joints)
    }
}

impl Index<VrHandJoint> for VrHandJoints {
    type Output = VrHandJointState;

    fn index(&self, joint: VrHandJoint) -> &VrHandJointState {
        &self.joints[joint as usize]
    }
}

/// A hand with a controller in it, or a tracked bare hand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VrHand {
    /// The OpenXR interaction profile the hand is used through, such as
    /// `/interaction_profiles/oculus/touch_controller`.
    pub interaction_profile: Option<String>,
    /// `/input/grip/pose`: the palm's centre when the hand closes on the
    /// controller. -Z runs through the tube the closed fingers make, from
    /// the little finger toward the thumb.
    pub grip: VrPose,
    /// `/input/aim/pose`: the pointing ray, -Z forward from the
    /// controller's tip. Where a laser or a shot starts.
    pub aim: VrPose,
    /// The palm's centre at its surface, -Z the way a straightened index
    /// finger points. Where a hand model goes.
    pub palm: VrPose,
    /// `None` unless the frontend tracks this hand's joints now.
    pub joints: Option<VrHandJoints>,
}

impl VrHand {
    fn from_raw(hand: &raw::retro_vr_hand_state) -> Option<Self> {
        if hand.flags & raw::RETRO_VR_HAND_ACTIVE == 0 {
            return None;
        }
        let interaction_profile = (!hand.interaction_profile.is_null()).then(|| {
            // SAFETY: a non-null profile is the frontend's C string, valid
            // until the next pose query or until `retro_run` returns. It is
            // copied before either.
            unsafe { CStr::from_ptr(hand.interaction_profile) }
                .to_string_lossy()
                .into_owned()
        });
        Some(Self {
            interaction_profile,
            grip: VrPose::from_raw(&hand.grip),
            aim: VrPose::from_raw(&hand.aim),
            palm: VrPose::from_raw(&hand.palm),
            joints: (hand.flags & raw::RETRO_VR_HAND_JOINTS != 0)
                .then(|| VrHandJoints::from_raw(hand)),
        })
    }
}

/// The user's hands as the frontend sampled them before this `run`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VrControllerPoses {
    /// `None` while nothing is in the hand.
    pub left: Option<VrHand>,
    /// `None` while nothing is in the hand.
    pub right: Option<VrHand>,
}

impl VrControllerPoses {
    pub(crate) fn from_raw(poses: &raw::retro_vr_controller_poses) -> Self {
        let [left, right] = &poses.hands;
        Self {
            left: VrHand::from_raw(left),
            right: VrHand::from_raw(right),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        VrControllerPoses, VrFrameEvent, VrFrameState, VrHandJoint, VrHandJointSource, VrHeadPose,
    };
    use crate::raw;

    #[test]
    fn hand_joints_follow_the_header_order() {
        for (index, joint) in VrHandJoint::ALL.into_iter().enumerate() {
            assert_eq!(joint as usize, index);
        }
        assert_eq!(VrHandJoint::LittleTip as usize, VrHandJoint::COUNT - 1);
    }

    #[test]
    fn frame_state_splits_eyes_and_drops_unknown_events() {
        let mut state = raw::retro_vr_frame_state {
            flags: raw::RETRO_VR_FRAME_TARGET_RESIZED | 1 << 7,
            ..Default::default()
        };
        state.eyes[1].fov_tan = [1.0, 2.0, 3.0, 4.0];
        state.eyes[1].position = [0.03, 0.0, 0.0];

        let state = VrFrameState::from_raw(&state);
        assert_eq!(state.events, VrFrameEvent::TargetResized);
        assert_eq!(state.left.position, [0.0; 3]);
        assert_eq!(state.right.position, [0.03, 0.0, 0.0]);
        assert_eq!((state.right.fov.left, state.right.fov.right), (1.0, 2.0));
        assert_eq!((state.right.fov.up, state.right.fov.down), (3.0, 4.0));
    }

    #[test]
    fn pose_parts_exist_only_with_their_flags() {
        let head = VrHeadPose::from_raw(&raw::retro_vr_head_pose {
            position: [1.0, 2.0, 3.0],
            linear_velocity: [4.0, 0.0, 0.0],
            angular_velocity: [0.0, 5.0, 0.0],
            flags: raw::RETRO_VR_HEAD_POSE_POSITION_VALID | raw::RETRO_VR_HEAD_POSE_VELOCITY_VALID,
            ..Default::default()
        });
        assert_eq!(head.position, Some([1.0, 2.0, 3.0]));
        assert_eq!(head.orientation, None);
        assert_eq!(head.linear_velocity, Some([4.0, 0.0, 0.0]));
        assert_eq!(head.angular_velocity, Some([0.0, 5.0, 0.0]));

        let mut poses = raw::retro_vr_controller_poses::default();
        let hand = &mut poses.hands[1];
        hand.flags = raw::RETRO_VR_HAND_ACTIVE
            | raw::RETRO_VR_HAND_JOINTS
            | raw::RETRO_VR_HAND_JOINTS_OPTICAL;
        hand.interaction_profile = c"/interaction_profiles/khr/simple_controller".as_ptr();
        hand.aim.orientation = [0.0, 0.0, 0.0, 1.0];
        // Tracked without valid means nothing.
        hand.aim.flags = raw::RETRO_VR_POSE_ORIENTATION_VALID
            | raw::RETRO_VR_POSE_ORIENTATION_TRACKED
            | raw::RETRO_VR_POSE_POSITION_TRACKED;
        let tip = &mut hand.joints[VrHandJoint::IndexTip as usize];
        tip.pose.position = [0.1, 0.2, 0.3];
        tip.pose.flags = raw::RETRO_VR_POSE_POSITION_VALID;
        tip.radius = 0.008;
        // A hand without ACTIVE is empty, whatever else it says.
        poses.hands[0].flags = raw::RETRO_VR_HAND_JOINTS;

        let poses = VrControllerPoses::from_raw(&poses);
        assert_eq!(poses.left, None);
        let right = poses.right.expect("active hand");
        assert_eq!(
            right.interaction_profile.as_deref(),
            Some("/interaction_profiles/khr/simple_controller")
        );
        assert_eq!(right.aim.orientation, Some([0.0, 0.0, 0.0, 1.0]));
        assert!(right.aim.orientation_tracked);
        assert_eq!(right.aim.position, None);
        assert!(!right.aim.position_tracked);
        assert_eq!(right.grip.orientation, None);

        let joints = right.joints.expect("tracked joints");
        assert_eq!(joints.source, Some(VrHandJointSource::Optical));
        assert_eq!(
            joints[VrHandJoint::IndexTip].pose.position,
            Some([0.1, 0.2, 0.3])
        );
        assert_eq!(joints[VrHandJoint::IndexTip].radius, Some(0.008));
        assert_eq!(joints[VrHandJoint::Wrist].pose.position, None);
        assert_eq!(joints[VrHandJoint::Wrist].radius, None);
        assert_eq!(
            joints.iter().nth(10).map(|(joint, _)| joint),
            Some(VrHandJoint::IndexTip)
        );
    }
}
