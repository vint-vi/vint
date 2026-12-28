"""Pad-only normal-speed benchmark for the home save. Requires a private Vint bench run."""
import argparse
import json
import math
from pathlib import Path
import time
from typing import NamedTuple

# The patio door animation, the passage beside the kitchen, and the turns.
# All distances are metres. The route never writes a pose or touches a save.
DOOR = (-2351.4143, -5523.874)
CENTER = -2350.39
FRONT, LIVING = -5533.47, -5525.85
TOLERANCE, SETUP_COAST = .35, .25


class WalkError(ValueError):
    """A failed setup or a walk which cannot be scored."""


class Pose(NamedTuple):
    unix_s: float
    frame: int
    x: float
    y: float
    z: float
    heading: float


def parse_pose(line):
    try:
        t, frame, x, y, z, yaw = line.split(b",")
        pose = Pose(float(t), int(frame), float(x), float(y), float(z), float(yaw))
    except (OverflowError, ValueError) as error:
        raise WalkError("invalid position row") from error
    if not all(math.isfinite(field) for field in pose) or pose.frame < 0:
        raise WalkError("non-finite position or invalid frame")
    return pose


def read_track(folder):
    return [parse_pose(line) for line in (folder/"track.csv").read_bytes().splitlines()[1:]]


def latest(data, now):
    complete = data.rpartition(b"\n")[0]
    pose = parse_pose(complete.rpartition(b"\n")[2])
    if not -.12 <= now - pose.unix_s < .75:
        raise WalkError("stale or future walk position")
    return pose


def steering(x, vx, towards):
    """Correct cross-track error with the left stick, slowing the correction near centre."""
    side = max(-.75, min(.75, 1.18 * (x - CENTER) + .61 * vx))
    return side, -towards * math.sqrt(1 - side*side)


def threshold(x, y):
    return math.hypot(x - DOOR[0], y - DOOR[1]) < .16


def on_deck(p):
    return (-2355.3 < p.x < -2352.15 and -5523.8 < p.y < -5521.95
            and abs(p.z - 7.018) < .1 and abs(p.heading - 117.78) < 15.)


def at_handle(p):
    return math.hypot(p.x + 2351.24, p.y + 5524.10) < .63 and abs(p.z - 7.018) < .1


def near_door_pose(p, x, y, radius, low, high):
    return (math.hypot(p.x-x, p.y-y) < radius and abs(p.z-7.018) < .10
            and low <= p.heading <= high)


def approach_stick(dx, dy):
    # Start a little inside the bearing. The camera follows the character into the turn.
    angle = max(.39, min(1.14, math.atan2(dx, max(.85, dy)) - .14))
    return -.95 * math.sin(angle), .95 * math.cos(angle)


def trim_approach(aim, before, p):
    # Camera follow changes the world direction of a held stick. Compare
    # actual travel with the remaining path to the handle at each sample.
    dx, dy = p.x-before.x, before.y-p.y
    if math.hypot(dx, dy) < .043:
        return aim
    target = math.atan2(-2351.17-p.x, p.y+5524.17)
    error = math.remainder(target - math.atan2(dx, dy), math.tau)
    angle = math.atan2(-aim[0], aim[1]) + max(-.15, min(.15, .29*error))
    angle = max(-.82, min(1.46, angle))
    return -.95 * math.sin(angle), .95 * math.cos(angle)


def entry_stick(x, y, vx):
    # Clear the door jamb before sidestepping around the low table.
    if y > -5524.51:
        return .14, .93
    side = max(-.7, min(.7, 1.2 * (x - CENTER) + .52 * vx))
    return side, math.sqrt(.95**2 - side**2)


def at_start(p):
    # Too far back and the chair traps the first step, even at a good heading.
    return LIVING-.65 <= p.y <= LIVING+.20 and abs(p.x-CENTER) <= .65 and abs(p.z-7.) <= .12


def at_sofa(p):
    """The seated indoor save, before pressing X. Exclude the chair and passage."""
    return (-2350.82 <= p.x <= -2349.42 and -5531.22 <= p.y <= -5530.34
            and abs(p.y+5530.634 + .46*(p.x-CENTER)) <= .12
            and abs(p.z-7.) < .1 and 62. <= p.heading <= 69.)


def outside_turn(p):
    """Trim the right-stick turn to the exit angle only on the outside approach."""
    wide = p.x < CENTER-1.10 or (p.x < CENTER-1. and p.heading >= 66.)
    if wide and p.y < LIVING-2.85 and 48. <= p.heading <= 88.:
        return max(.28, min(.54, .38 + (p.heading-62.)*.01))
    return 0.


def outside_steering(p):
    # The 4K approach can stop just inside the camera-turn boundary with
    # the player still facing the chair. Track actual travel in this strip
    # too, without adding an extra camera turn.
    return (p.x < CENTER-.85 and p.y < LIVING-2.85 and 48. <= p.heading <= 88.)


def sidestep_turn(p):
    """Turn the camera back towards the hall after sliding along the sofa."""
    if p.y < LIVING-3. and 25. <= p.heading < 66.:
        return min(.56, (75.-p.heading)*.018)
    return 0.


def sofa_aim(aim, before, p, sidestep=False):
    """Trim the camera-relative stick from actual travel after clearing the sofa."""
    dx, dy = before.x-p.x, p.y-before.y
    if math.hypot(dx, dy) < .045:
        return aim
    observed = math.atan2(dx, dy)
    # A straight approach from the sofa's near end can just clip the
    # chair, turning the camera away from the passage. Leave room for
    # the corner and fade the offset out before reaching the start.
    clearance = .14*min(1., max(0., LIVING-p.y-1.)) if sidestep else 0.
    target = math.atan2(p.x-CENTER+clearance, max(.60, min(1.20, LIVING-p.y)))
    correction = math.remainder(target-observed, math.tau)
    # After stepping sideways the automatic camera can turn past 90
    # degrees. The forward-only clamp would send us back into the chair.
    limit = .22 if sidestep else .14
    angle = math.atan2(aim[0], -aim[1]) + max(-limit, min(limit, .27*correction))
    if not sidestep:
        angle = max(-1.42, min(1.42, angle))
    return .96*math.sin(angle), -.96*math.cos(angle)


def crossed(y, target):
    # Compare coordinates like both independent scorers. Subtracting two
    # large coordinates first can move an exact boundary one sample later.
    return y <= target + TOLERANCE if target == FRONT else y >= target - TOLERANCE


def route_metrics(rows, laps, *, setup=False):
    if len(rows) < 2 or laps < 1 or abs(rows[0].y - LIVING) > .65:
        raise WalkError("walk did not start inside the living room")
    distance = deviation = 0.
    crossings = []
    target = FRONT
    return_target = LIVING - SETUP_COAST if setup else LIVING
    for i, p in enumerate(rows):
        if not all(math.isfinite(v) for v in p):
            raise WalkError("position is not finite")
        deviation = max(deviation, abs(p.x - CENTER))
        if (deviation > .95 or not FRONT - .85 <= p.y <= LIVING + .85
                or not 6.88 <= p.z <= 7.12):
            raise WalkError("outside the indoor route")
        if i:
            before = rows[i-1]
            dt = p.unix_s - before.unix_s
            moved = math.hypot(p.x-before.x, p.y-before.y)
            if not 0 < dt < .75 or p.frame < before.frame or moved > .16 + 2.0 * dt:
                raise WalkError("discontinuity in position, frame number or time")
            distance += moved
        if crossed(p.y, target):
            crossings.append(i)
            target = return_target if target == FRONT else FRONT
    if len(crossings) != laps*2 or abs(rows[-1].y - LIVING) > .65:
        raise WalkError("missing turn or incomplete return")
    times = [rows[i].unix_s - rows[j].unix_s for j, i in zip([0] + crossings[:-1], crossings)]
    seconds = rows[-1].unix_s - rows[0].unix_s
    speed = distance/seconds
    if not .8 <= speed <= 1.45 or not all(5 < t < 10 for t in times):
        raise WalkError("turn duration or walking speed out of range")
    return dict(crossings=len(crossings), seconds=seconds, meters=distance, mps=speed,
                max_cross_track_m=deviation, crossing_seconds=times)


class Pad:
    """Attach only to the live pad and recorder of an opted-in, private run."""

    references = False

    def __init__(self, folder):
        self.folder = Path(folder).resolve()
        self.track = self.folder / "track.csv"
        self.pad = self.folder / "pad.txt"
        env = json.loads((self.folder/"manifest.json").read_text())["env"]
        self.references = env.get("VINT_HOUSE_REFERENCES") == "1"
        if (env.get("VINT_HOUSE_WALK") != "1" or env.get("VINT_DRIVE_BENCH") != "1"
                or env.get("VINT_DRIVE_MANUAL", "0") != "0" or "VINT_DRIVE_NODE" in env):
            raise WalkError("this is not a house walk")
        for key, target in (("VINT_DRIVE_DIR", self.folder), ("VINT_INPUT_LIVE", self.pad),
                            ("VINT_DATA_DIR", self.folder/"data")):
            if not target.exists() or Path(env.get(key, "")).resolve() != target:
                raise WalkError(f"{key} points outside the walk")
        if (not self.pad.is_file() or self.pad.stat().st_nlink != 1 or not self.track.is_file()
                or self.track.resolve() != self.track or self.track.stat().st_nlink != 1):
            raise WalkError("missing position recorder or shared input file")
        self.active()
        self.sticks = {"l": (0., 0.), "r": (0., 0.)}

    def active(self):
        if any((self.folder/name).exists() for name in ("done.txt", "stop", "finish")):
            raise WalkError("walk has stopped")

    def pose(self):
        with self.track.open("rb") as f:
            f.seek(max(0, f.seek(0, 2)-480))
            return latest(f.read(), time.time())

    def stick(self, side, x, y):
        point = round(x, 3), round(y, 3)
        if side not in self.sticks or not math.hypot(x, y) <= 1.001:
            raise WalkError("bad stick value")
        if self.sticks[side] != point:
            with self.pad.open("a") as f:
                f.write(f"stick {side} {point[0]:.3f} {point[1]:.3f}\n")
            self.sticks[side] = point

    def center(self):
        for side in self.sticks:
            self.stick(side, 0., 0.)

    def approach(self):
        spawn = self.pose()
        if not on_deck(spawn):
            raise WalkError("unexpected deck position or direction")
        self.active()
        self.stick("r", -.85, 0.)
        time.sleep(.87)
        self.stick("r", 0., 0.)
        time.sleep(.85)
        aim = approach_stick(-2351.24-spawn.x, spawn.y+5524.10)
        before = spawn
        deadline = time.monotonic() + 5.
        while time.monotonic() < deadline:
            self.active()
            p = self.pose()
            if not (-2355.4 < p.x < -2350.48 and -5524.6 < p.y < -5521.9 and abs(p.z-7.) < .12):
                raise WalkError("outside the patio")
            if p.x >= -2351.48:
                break
            if p.unix_s > before.unix_s:
                aim = trim_approach(aim, before, p)
                before = p
            self.stick("l", *aim)
            time.sleep(.04)
        self.center()
        time.sleep(1.65)

    def reposition(self, before, x, y, duration, *, jamb_turn=False):
        """One unscored correction, with neutral input and a fresh pose between moves."""
        self.active()
        if any((self.folder / f).exists() for f in ("walk-start.json", "walk.json")):
            raise WalkError("cannot reposition after timing")
        try:
            self.stick("l", x, y)
            time.sleep(duration)
        finally:
            self.center()
        time.sleep(1.15)
        self.active()
        p = self.pose()
        turned = (jamb_turn and near_door_pose(before, -2350.26, -5524.03, .19, -150., -88.)
                  and near_door_pose(p, -2350.24, -5524.03, .09, 141., 172.))
        if (p.unix_s <= before.unix_s or p.frame <= before.frame
                or not (turned or .15 < math.hypot(p.x-before.x, p.y-before.y) < 2.)):
            raise WalkError("unexpected setup movement")
        return p

    def open_door(self):
        self.active()
        p = self.pose()
        edge = near_door_pose(p, -2350.85, -5523.61, .055, -111., -87.)
        if edge or (not at_handle(p) and near_door_pose(p, -2350.81, -5523.57, .21, -135., -75.)):
            p = self.reposition(p, .88, -.34, .72)
        if not at_handle(p):
            raise WalkError("door handle out of reach")
        with self.pad.open("a") as f:
            f.write("press Y 230\n")
        time.sleep(3.25)
        self.active()
        p = self.pose()
        if not threshold(p.x, p.y) or abs(abs(p.heading)-180.) > 6. or abs(p.z-7.) > .12:
            raise WalkError("door animation did not finish at the threshold")
        return p

    def clear_jamb(self, p):
        """Recover only from known positions at the right jamb."""
        if not near_door_pose(p, -2350.26, -5524.03, .19, -150., -88.):
            raise WalkError("unexpected position at the door jamb")
        p = self.reposition(p, .9, -.3, 1.15, jamb_turn=True)
        if near_door_pose(p, -2350.24, -5524.03, .09, 141., 172.):
            p = self.reposition(p, .55, -.82, 1.07)
            if not near_door_pose(p, -2351.52, -5524.08, .20, 98., 138.):
                raise WalkError("unexpected position after the sidestep")
            p = self.reposition(p, .89, .35, 1.24)
            if not near_door_pose(p, -2351.56, -5525.53, .25, 105., 158.):
                raise WalkError("unexpected position after passing the table")
            return self.reposition(p, -.68, .68, 1.09)
        if not near_door_pose(p, -2351.01, -5524.13, .28, 118., 180.):
            raise WalkError("did not clear the jamb")
        p = self.reposition(p, .9, .36, 1.24)
        if near_door_pose(p, -2350.59, -5524.02, .15, -180., -155.):
            # A short sidestep sometimes ends facing the jamb again.
            # Approach the inside edge, then pass the chair at an angle.
            p = self.reposition(p, .55, -.82, .92)
            if not near_door_pose(p, -2351.71, -5524.34, .22, 95., 136.):
                raise WalkError("unexpected position on the inside edge")
            p = self.reposition(p, .89, .35, 1.04)
            if not near_door_pose(p, -2351.72, -5525.31, .25, 120., 175.):
                raise WalkError("could not pass the chair")
            return self.reposition(p, -.66, .73, 1.27)
        if near_door_pose(p, -2351.26, -5524.92, .20, 135., 180.):
            p = self.reposition(p, .33, .90, .54)
            if not near_door_pose(p, -2351.19, -5525.33, .23, -180., -140.):
                raise WalkError("short step did not clear the table")
            return self.reposition(p, -.50, .82, 1.12)
        # From the exposed edge of the table, aim farther down the passage.
        if near_door_pose(p, -2351.11, -5525.28, .12, 131., 153.):
            return self.reposition(p, -.44, .85, 1.08)

        if not near_door_pose(p, -2351.37, -5525.47, .30, 110., 172.):
            raise WalkError("unexpected position beside the table")
        x, y = (-.68, .68) if p.x < -2351.37 else (-.60, .75)
        return self.reposition(p, x, y, 1.15)

    def sofa_pose(self):
        self.active()
        if any((self.folder / f).exists() for f in ("walk-before", "walk-start.json", "walk.json")):
            raise WalkError("cannot set up after the first reference or timing")
        p = self.pose()
        if not (abs(p.x-CENTER) < 1.8 and -5531.4 <= p.y <= -5525.25 and abs(p.z-7.) < .12):
            raise WalkError("outside the sofa approach")
        return p

    def leave_sofa(self):
        """Walk from the indoor save to the usual start, entirely before recording."""
        initial = self.sofa_pose()
        if not at_sofa(initial):
            raise WalkError("expected the seated indoor start")
        time.sleep(.6)
        # Heavy profiling can produce just twelve frames in 600 ms.
        # Give a progressing, stationary sample one more tracking interval.
        for attempt in range(2):
            p = self.sofa_pose()
            if (not at_sofa(p) or p.frame <= initial.frame or p.unix_s <= initial.unix_s
                    or math.hypot(p.x-initial.x, p.y-initial.y) > .08
                    or abs(p.heading-initial.heading) > 1.):
                raise WalkError("wait for the seated pose to settle")
            if p.frame > initial.frame + 12:
                break
            if attempt == 0:
                time.sleep(.2)
        else:
            raise WalkError("wait for the seated pose to settle")

        def move(side, x, y, duration, rest):
            before = self.sofa_pose()
            try:
                self.stick(side, x, y)
                time.sleep(duration)
            finally:
                self.center()
            time.sleep(rest)
            after = self.sofa_pose()
            if after.frame <= before.frame or after.unix_s <= before.unix_s:
                raise WalkError("no new position after setup input")
            return after

        with self.pad.open("a") as f:
            f.write("press X 200\n")
        time.sleep(1.8)
        move("r", -.85, 0., 1.15, .85)
        move("l", 0., -.96, 1.6, 2.)
        move("r", -.85, 0., .63, .45)
        p = move("l", .45, -.89, 2.5, 1.35)
        sidestep = p.x > -2349.7 and p.y < -5529.9
        if sidestep:
            # Clear the chair before turning up the passage. The distance
            # travelled in a fixed interval varies with the exit animation.
            # Release on the measured crossing, allowing room to coast.
            before = self.sofa_pose()
            try:
                self.stick("l", .97, 0.)
                for _ in range(36):
                    time.sleep(.06)
                    cross = self.sofa_pose()
                    if cross.frame > before.frame and cross.x <= CENTER+.02:
                        break
                else:
                    raise WalkError("could not clear the sofa")
            finally:
                self.center()
            time.sleep(1.6)
            after = self.sofa_pose()
            if after.unix_s <= cross.unix_s:
                raise WalkError("no new position after sidestep")
            turn = sidestep_turn(after)
            if turn:
                move("r", -.85, 0., turn, .45)
        # With the camera turned farther left the same input can leave the
        # player outside the chair. Steer back before reaching its corner.
        outside = outside_turn(p)
        track_outside = outside_steering(p)
        if outside:
            move("r", .85, 0., outside, .45)
        before = None
        side = -.82 if track_outside else .4
        aim = side, -math.sqrt(.96**2-side**2)
        try:
            for _ in range(64):
                p = self.sofa_pose()
                if p.y >= -5526.48:
                    break
                if sidestep or track_outside:
                    if before is not None:
                        aim = sofa_aim(aim, before, p, sidestep=sidestep)
                    before = p
                else:
                    side = min(.79, max(-.79, (p.x-CENTER)*1.3))
                    aim = side, -math.sqrt(.96**2-side**2)
                self.stick("l", *aim)
                time.sleep(.1)
        finally:
            self.center()
        time.sleep(1.4)
        p = self.sofa_pose()
        if LIVING-.65 <= p.y <= LIVING+.1 and .65 < abs(p.x-CENTER) < 1.23:
            p = self.reposition(p, math.copysign(.94, p.x-CENTER), -.12, .78)
        if not at_start(p):
            raise WalkError(f"could not align from the sofa at {p}")

    def find_start(self):
        """Wait for a known stable spawn before the first controller action."""
        until = time.monotonic() + 70.
        while time.monotonic() < until:
            self.active()
            if self.pad.stat().st_size or any((self.folder/f).exists() for f in
                    ("walk-setup.json", "walk-before", "walk-start.json", "walk.json")):
                raise WalkError("automatic start requires a fresh walk")
            p = self.pose()
            stage = "sofa" if at_sofa(p) else "deck" if on_deck(p) else None
            if stage is not None:
                time.sleep(.6)
                self.active()
                q = self.pose()
                if ((at_sofa if stage == "sofa" else on_deck)(q)
                        and q.frame > p.frame + 12 and q.unix_s > p.unix_s
                        and math.hypot(q.x-p.x, q.y-p.y) < .08
                        and abs(q.heading-p.heading) < 1.):
                    return stage
            time.sleep(.3)
        raise WalkError("no stable sofa or deck start")

    def enter(self, stage="deck"):
        """Do the unscored setup. Stop short of the table inside the patio door."""
        if stage == "sofa":
            self.leave_sofa()
            return
        try:
            if stage == "deck":
                self.approach()
            if stage in ("deck", "handle"):
                self.open_door()
            p = self.pose()
            if not threshold(p.x, p.y) or abs(abs(p.heading)-180.) > 12. or abs(p.z-7.) > .12:
                raise WalkError("expected open door at the threshold")
            before, vx = None, 0.
            deadline = time.monotonic() + 4.
            while time.monotonic() < deadline:
                self.active()
                p = self.pose()
                if before and p.unix_s == before.unix_s:
                    time.sleep(.025)
                    continue
                if not (-2352.1 < p.x < -2349.4 and -5526.5 < p.y < -5523.5 and abs(p.z-7.) < .22):
                    raise WalkError("outside the doorway")
                if p.y <= LIVING + .29:
                    break
                if before:
                    vx = .5*vx + .5*(p.x-before.x)/(p.unix_s-before.unix_s)
                self.stick("l", *entry_stick(p.x, p.y, vx))
                before = p
                time.sleep(.065)
        finally:
            self.center()
        time.sleep(1.)
        p = self.pose()
        if not at_start(p):
            p = self.clear_jamb(p)
        if not at_start(p):
            raise WalkError("could not align in the living room")

    def pictures(self, start):
        """Two untimed still sequences, then a pan and recovery. Never score them."""
        shots = []

        def series(name, count):
            for _ in range(count):
                self.active()
                i = len(shots)+1
                before = self.pose()
                (self.folder/f"picture-{i:03}").touch(exist_ok=False)
                deadline = time.monotonic()+8.
                while True:
                    self.active()
                    ready = [p for p in self.folder.glob("walk-*.png")
                             if p.stem[5:].isdigit() and p.stat().st_size > 32]
                    if len(ready) == i:
                        path = max(ready, key=lambda p: int(p.stem[5:]))
                        with path.open("rb") as f:
                            f.seek(-8, 2)
                            if f.read(4) == b"IEND":
                                break
                    if time.monotonic() >= deadline:
                        raise WalkError("missing picture or incomplete PNG")
                    time.sleep(.02)
                shots.append(dict(scene=name, file=path.name, frame=int(path.stem[5:]),
                                  pose=before._asdict()))

        time.sleep(1.)
        series(start, 10)
        if start != "living":
            self.enter(start)
        time.sleep(1.)
        series("room", 10)
        try:
            self.stick("r", .43, 0.)
            series("pan", 6)
        finally:
            self.center()
        series("recovery", 8)
        with (self.folder/"pictures.json").open("x") as f:
            json.dump(shots, f, indent=2, allow_nan=False)
        (self.folder/"finish").touch(exist_ok=False)

    def settle_route(self):
        """Approach from the hall once so camera drift from the sofa can settle."""
        self.active()
        marker = self.folder / "walk-setup.json"
        if any((self.folder / name).exists() for name in (
                "walk-before", "walk-start.json", "walk.json", marker.name)):
            raise WalkError("route setup must precede references and timing and cannot repeat")
        if not at_start(self.pose()):
            raise WalkError("clear the chair before route setup")
        with marker.open("x") as f:
            start, turn, end = self.circuit(setup=True)
            json.dump(dict(start=start.unix_s, turn=turn.unix_s, end=end.unix_s), f)
        time.sleep(1.4)
        self.active()
        if not at_start(self.pose()):
            raise WalkError("outside the living room after route setup")

    def record(self):
        self.active()
        marker = self.folder / "walk-start.json"
        result = self.folder / "walk.json"
        if marker.exists() or result.exists():
            raise WalkError("a circuit was already attempted")
        if not at_start(self.pose()):
            raise WalkError("clear the chair before settling")
        if self.references:
            time.sleep(1.5)
            self.active()
            (self.folder / "walk-before").touch(exist_ok=False)
            time.sleep(5.5)
        else:
            time.sleep(7.)
        self.active()
        ready = self.pose()
        if not at_start(ready):
            raise WalkError("not ready to start")
        with marker.open("x") as f:
            json.dump(ready._asdict(), f)
        start, turn, end = self.circuit()
        if self.references:
            time.sleep(.85)
            self.active()
            (self.folder / "walk-after").touch(exist_ok=False)
            time.sleep(1.15)
        else:
            time.sleep(2.)
        complete = self.track.read_bytes().rpartition(b"\n")[0]
        rows = [parse_pose(line) for line in complete.splitlines()[1:]]
        window = [p for p in rows if start.unix_s <= p.unix_s <= end.unix_s]
        metrics = route_metrics(window, 1)
        if window[0] != start or window[-1] != end or turn not in window:
            raise WalkError("recorder lost a route boundary")
        with result.open("x") as f:
            json.dump(dict(laps=1, start=start.unix_s, turn=turn.unix_s, end=end.unix_s,
                           route=metrics), f, indent=2)
        self.active()
        (self.folder / "finish").touch(exist_ok=False)
        return metrics

    def circuit(self, *, setup=False):
        start = self.pose()
        if not at_start(start):
            raise WalkError("start outside the living room")
        try:
            turn = self.cross(-1)
            # The first approach has to stop at the living-room start.
            # Centre slightly earlier to allow the player to coast to rest.
            end = self.cross(1, coast=SETUP_COAST) if setup else self.cross(1)
            return start, turn, end
        finally:
            self.center()

    def cross(self, towards, *, coast=0.):
        """One pass with continuous position feedback. Do not stop between passes."""
        start = time.monotonic()
        target = FRONT if towards == -1 else LIVING - coast
        before, vx = None, 0.
        while time.monotonic() - start < 11:
            self.active()
            p = self.pose()
            if before and p.unix_s == before.unix_s:
                time.sleep(.025)
                continue
            if abs(p.x - CENTER) > 1.25 or not 6.88 < p.z < 7.12:
                raise WalkError("off course")
            if crossed(p.y, target):
                return p
            if before:
                vx = .5 * vx + .5 * (p.x-before.x)/(p.unix_s-before.unix_s)
            self.stick("l", *steering(p.x, vx, towards))
            before = p
            time.sleep(.065)
        raise WalkError("walk did not reach its turn")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="private run with a live track.csv")
    parser.add_argument("--settle-route", action="store_true",
                        help="use one unscored approach from the hall before references and timing")
    parser.add_argument("--screen", action="store_true",
                        help="end a screening run after the first approach from the hall")
    parser.add_argument("--start", choices=["deck", "handle", "threshold", "living", "sofa", "auto"], default="deck",
                        help="resume at a known position, or wait for a fresh deck or sofa spawn with auto")
    args = parser.parse_args()
    driver = Pad(args.folder)
    mode = json.loads((driver.folder/"manifest.json").read_text()).get("mode")
    screening = mode == "screen"
    if args.screen != screening or (screening and (args.start != "auto" or args.settle_route)):
        raise WalkError("screening requires a screen manifest, --start auto and --screen only")
    if (driver.folder/"walk-start.json").exists() or (driver.folder/"walk.json").exists():
        raise WalkError("a circuit was already attempted")
    start = driver.find_start() if args.start == "auto" else args.start
    print("Setup", start, driver.pose(), flush=True)
    if mode == "pictures":
        driver.pictures(start)
        return
    if start != "living":
        driver.enter(start)
    if args.settle_route or screening:
        driver.settle_route()
    if screening:
        driver.active()
        (driver.folder/"finish").touch(exist_ok=False)
        return
    print("Living room", driver.pose(), flush=True)
    print(json.dumps(driver.record(), indent=2))


if __name__ == "__main__":
    main()
