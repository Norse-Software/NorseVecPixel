#!/usr/bin/env python3
"""Writes a small, simple CMYK ICC profile for tests: crates/nvp-color/tests/fixtures/naive-cmyk.icc.

It is NOT a print profile. It describes an idealised ink model, RGB = (1-C)(1-K) etc. with sRGB
primaries, so every sRGB colour has a CMYK value and back. That makes round trips testable
without shipping a real press profile (those have their own licences). Own work, MIT.
"""
import struct, math, sys

def srgb_to_lin(v): return v/12.92 if v <= 0.04045 else ((v+0.055)/1.055)**2.4
def lin_to_srgb(v):
    v = min(max(v, 0.0), 1.0)
    return v*12.92 if v <= 0.0031308 else 1.055*v**(1/2.4)-0.055
# sRGB -> XYZ (D50, Bradford adapted)
M = [[0.4360747, 0.3850649, 0.1430804],
     [0.2225045, 0.7168786, 0.0606169],
     [0.0139322, 0.0971045, 0.7141733]]
def inv3(m):
    a,b,c = m[0]; d,e,f = m[1]; g,h,i = m[2]
    det = a*(e*i-f*h)-b*(d*i-f*g)+c*(d*h-e*g)
    return [[(e*i-f*h)/det,(c*h-b*i)/det,(b*f-c*e)/det],
            [(f*g-d*i)/det,(a*i-c*g)/det,(c*d-a*f)/det],
            [(d*h-e*g)/det,(b*g-a*h)/det,(a*e-b*d)/det]]
MI = inv3(M)
WHITE = (0.9642, 1.0, 0.8249)
def f(t): return t**(1/3) if t > 216/24389 else (24389/27*t+16)/116
def finv(t): return t**3 if t**3 > 216/24389 else (116*t-16)/(24389/27)
def rgb_to_lab(r,g,b):
    lin = [srgb_to_lin(r),srgb_to_lin(g),srgb_to_lin(b)]
    xyz = [sum(M[i][j]*lin[j] for j in range(3)) for i in range(3)]
    fx,fy,fz = [f(xyz[i]/WHITE[i]) for i in range(3)]
    return 116*fy-16, 500*(fx-fy), 200*(fy-fz)
def lab_to_rgb(L,a,b):
    fy=(L+16)/116; fx=fy+a/500; fz=fy-b/200
    xyz=[finv(fx)*WHITE[0], finv(fy)*WHITE[1], finv(fz)*WHITE[2]]
    lin=[sum(MI[i][j]*xyz[j] for j in range(3)) for i in range(3)]
    return [lin_to_srgb(v) for v in lin]
def cmyk_to_rgb(c,m,y,k): return ((1-c)*(1-k),(1-m)*(1-k),(1-y)*(1-k))
def rgb_to_cmyk(r,g,b):
    r,g,b=[min(max(v,0.0),1.0) for v in (r,g,b)]
    k=1-max(r,g,b)
    if k>=1: return (0,0,0,1)
    return ((1-r-k)/(1-k),(1-g-k)/(1-k),(1-b-k)/(1-k),k)
def enc_lab(L,a,b):
    return (int(min(max(round(L*652.8),0),65535)),
            int(min(max(round((a+128)*256),0),65535)),
            int(min(max(round((b+128)*256),0),65535)))
def dec_lab(L,a,b): return (L/652.8, a/256-128, b/256-128)
def fix(v): return struct.pack('>i', int(round(v*65536)))

def mft2(inch, outch, grid, clut):
    out = b'mft2'+b'\0\0\0\0'+bytes([inch,outch,grid,0])
    for v in (1,0,0,0,1,0,0,0,1): out += fix(v)
    out += struct.pack('>HH',2,2)
    out += b''.join(struct.pack('>HH',0,65535) for _ in range(inch))
    out += b''.join(struct.pack('>H',v) for v in clut)
    out += b''.join(struct.pack('>HH',0,65535) for _ in range(outch))
    return out

def a2b0():
    n=9; clut=[]
    for c in range(n):
        for m in range(n):
            for y in range(n):
                for k in range(n):
                    rgb=cmyk_to_rgb(c/(n-1),m/(n-1),y/(n-1),k/(n-1))
                    clut += enc_lab(*rgb_to_lab(*rgb))
    return mft2(4,3,n,clut)

def b2a0():
    n=17; clut=[]
    for li in range(n):
        for ai in range(n):
            for bi in range(n):
                L,a,b = dec_lab(li/(n-1)*65535, ai/(n-1)*65535, bi/(n-1)*65535)
                rgb = lab_to_rgb(L,a,b)
                cmyk = rgb_to_cmyk(*rgb)
                clut += [int(round(v*65535)) for v in cmyk]
    return mft2(3,4,n,clut)

def text_desc(s):
    b=s.encode('ascii')+b'\0'
    return b'desc'+b'\0\0\0\0'+struct.pack('>I',len(b))+b+b'\0\0\0\0'+b'\0\0\0\0'+struct.pack('>HB',0,0)+b'\0'*67
def text(s): return b'text'+b'\0\0\0\0'+s.encode('ascii')+b'\0'
def xyz(x,y,z): return b'XYZ '+b'\0\0\0\0'+fix(x)+fix(y)+fix(z)

tags=[('desc',text_desc('Norse Vecpixel naive CMYK (test only)')),('cprt',text('Own work, MIT')),
      ('wtpt',xyz(*WHITE)),('A2B0',a2b0()),('B2A0',b2a0())]
body=b''; table=b''; off=128+4+12*len(tags)
for sig,data in tags:
    pad=(-len(data))%4
    table+=sig.encode()+struct.pack('>II',off+len(body),len(data))
    body+=data+b'\0'*pad
total=off+len(body)
hdr=struct.pack('>I',total)+b'\0\0\0\0'+struct.pack('>I',0x02400000)+b'prtr'+b'CMYK'+b'Lab '
hdr+=struct.pack('>6H',2026,10,8,0,0,0)+b'acsp'+b'\0\0\0\0'+b'\0\0\0\0'+b'\0\0\0\0'+b'\0\0\0\0'+b'\0'*8+struct.pack('>I',0)
hdr+=fix(0.9642)+fix(1.0)+fix(0.8249)+b'\0\0\0\0'+b'\0'*44
assert len(hdr)==128,len(hdr)
out=hdr+struct.pack('>I',len(tags))+table+body
path='crates/nvp-color/tests/fixtures/naive-cmyk.icc'
open(path,'wb').write(out); print(path,len(out))
