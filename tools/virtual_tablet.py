#!/usr/bin/env python3
"""A virtual graphics tablet (uinput). Usage: virtual_tablet.py script.json
script = list of steps: ["wait", s] | ["prox", 0/1] | ["move", x, y] (0..1 of the tablet) |
["touch", pressure 0..1] | ["lift"] | ["tilt", x, y]
"""
import fcntl, os, struct, sys, time, json
EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
ABS_X, ABS_Y, ABS_PRESSURE, ABS_TILT_X, ABS_TILT_Y = 0, 1, 0x18, 0x1a, 0x1b
BTN_TOOL_PEN, BTN_TOUCH, BTN_STYLUS = 0x140, 0x14a, 0x14b
UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_ABSBIT, UI_SET_PROPBIT = 0x40045564, 0x40045565, 0x40045567, 0x4004556e
UI_DEV_SETUP, UI_ABS_SETUP, UI_DEV_CREATE, UI_DEV_DESTROY = 0x405c5503, 0x401c5504, 0x5501, 0x5502
XMAX, YMAX, PMAX = 20000, 15000, 8191
fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
def io(req, val=0): fcntl.ioctl(fd, req, val)
for e in (EV_KEY, EV_ABS, EV_SYN): io(UI_SET_EVBIT, e)
for k in (BTN_TOOL_PEN, BTN_TOUCH, BTN_STYLUS): io(UI_SET_KEYBIT, k)
for a in (ABS_X, ABS_Y, ABS_PRESSURE, ABS_TILT_X, ABS_TILT_Y): io(UI_SET_ABSBIT, a)
io(UI_SET_PROPBIT, 0)
setup = struct.pack("HHHH80sI", 3, 0x56a, 0x37, 1, b"Virtual Pen Tablet", 0)
fcntl.ioctl(fd, UI_DEV_SETUP, setup)
def absset(code, mn, mx, res=0):
    fcntl.ioctl(fd, UI_ABS_SETUP, struct.pack("HHiiiiii"[:2] + "iiiii", code, 0, 0, mn, mx, 0, 0, res)[:28] if False else struct.pack("=HHiiiiii", code, 0, 0, mn, mx, 0, 0, res))
absset(ABS_X, 0, XMAX, 100); absset(ABS_Y, 0, YMAX, 100); absset(ABS_PRESSURE, 0, PMAX)
absset(ABS_TILT_X, -64, 63); absset(ABS_TILT_Y, -64, 63)
io(UI_DEV_CREATE)
def ev(t, c, v):
    os.write(fd, struct.pack("llHHi", 0, 0, t, c, v))
def syn(): ev(EV_SYN, 0, 0)
time.sleep(2.0)
x, y, p = 0.5, 0.5, 0.0
for step in json.load(open(sys.argv[1])):
    op = step[0]
    if op == "wait": time.sleep(step[1]); continue
    if op == "prox": ev(EV_KEY, BTN_TOOL_PEN, step[1])
    if op == "move": x, y = step[1], step[2]
    if op == "touch": p = step[1]; ev(EV_KEY, BTN_TOUCH, 1)
    if op == "pressure": p = step[1]
    if op == "lift": p = 0.0; ev(EV_KEY, BTN_TOUCH, 0)
    if op == "tilt": ev(EV_ABS, ABS_TILT_X, int(step[1])); ev(EV_ABS, ABS_TILT_Y, int(step[2]))
    ev(EV_ABS, ABS_X, int(x * XMAX)); ev(EV_ABS, ABS_Y, int(y * YMAX)); ev(EV_ABS, ABS_PRESSURE, int(p * PMAX))
    syn(); time.sleep(0.012)
time.sleep(0.5)
io(UI_DEV_DESTROY)
