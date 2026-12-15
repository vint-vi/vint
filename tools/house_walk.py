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
TOLERANCE = .35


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


def route_metrics(rows, laps):
    if len(rows) < 2 or laps < 1 or abs(rows[0].y - LIVING) > .65:
        raise WalkError("walk did not start inside the living room")
    distance = 0.
    crossings = []
    target = FRONT
    deviation = 0.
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
        if (p.y <= target + TOLERANCE if target == FRONT else p.y >= target - TOLERANCE):
            crossings.append(i)
            target = LIVING if target == FRONT else FRONT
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
            raise WalkError("unexpected doorway movement")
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

    def enter(self, stage="deck"):
        """Do the unscored setup. Stop short of the table inside the patio door."""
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

    def circuit(self):
        start = self.pose()
        if not at_start(start):
            raise WalkError("start outside the living room")
        try:
            turn = self.cross(-1)
            end = self.cross(1)
            return start, turn, end
        finally:
            self.center()

    def cross(self, towards):
        """One pass with continuous position feedback. Do not stop between passes."""
        start = time.monotonic()
        target = FRONT if towards == -1 else LIVING
        before, vx = None, 0.
        while time.monotonic() - start < 11:
            self.active()
            p = self.pose()
            if before and p.unix_s == before.unix_s:
                time.sleep(.025)
                continue
            if abs(p.x - CENTER) > 1.25 or not 6.88 < p.z < 7.12:
                raise WalkError("off course")
            if towards * (p.y-target) >= -TOLERANCE:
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
    parser.add_argument("--start", choices=["deck", "handle", "threshold", "living"], default="deck",
                        help="resume setup only at a known position before the single timed circuit")
    args = parser.parse_args()
    driver = Pad(args.folder)
    if (driver.folder/"walk-start.json").exists() or (driver.folder/"walk.json").exists():
        raise WalkError("a circuit was already attempted")
    print("Setup", driver.pose(), flush=True)
    if args.start != "living":
        driver.enter(args.start)
    print("Living room", driver.pose(), flush=True)
    print(json.dumps(driver.record(), indent=2))


if __name__ == "__main__":
    main()
