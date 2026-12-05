#!/usr/bin/env python3
"""Makes a small Photos library for the page's checks, served beside the page.

The page reads a real library through a folder its visitor chooses, which nothing can choose
for a check. With `?library=library/` in its address it reads this one instead, with ordinary
requests (src/photos_page.rs). It is laid out as Photos lays its own out: the database in WAL
mode with its last writes still in the journal, originals under `originals/<X>/`, and Photos'
own previews of them under `resources/derivatives/`.

    make-library.py          a library of four photos and a video, with one album
    make-library.py change   then, as if in Photos: one photo added, one deleted, the album renamed
    make-library.py many N   then N more photos in the database, with no files behind them

The RAW original is a NEF from $RAW_SAMPLES (default: ../Laika/fixtures/raw). Without one the
library is made without a RAW. Pictures are converted with macOS's `sips`.
"""

import json
import os
import shutil
import sqlite3
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
WORK = os.path.join(HERE, "..", "target", "library-work")
OUT = os.path.join(HERE, "..", "dist", "library")
NAME = "Test Library.photoslibrary"
SAMPLES = os.environ.get("RAW_SAMPLES", os.path.join(HERE, "..", "..", "..", "Laika", "fixtures", "raw"))

# The library's name for each photo, as Photos makes them up. Each is filed under its first letter.
RAW = "A1B2C3D4-0001-4000-8000-000000000001"
JPEG = "B1B2C3D4-0002-4000-8000-000000000002"
PNG = "C1B2C3D4-0003-4000-8000-000000000003"
HEIC = "D1B2C3D4-0004-4000-8000-000000000004"
VIDEO = "E1B2C3D4-0005-4000-8000-000000000005"
ADDED = "F1B2C3D4-0006-4000-8000-000000000006"

SCHEMA = """
PRAGMA journal_mode = WAL;
PRAGMA wal_autocheckpoint = 0;
CREATE TABLE Z_PRIMARYKEY (Z_ENT INTEGER PRIMARY KEY, Z_NAME VARCHAR, Z_SUPER INTEGER, Z_MAX INTEGER);
INSERT INTO Z_PRIMARYKEY VALUES (2,'AdditionalAssetAttributes',0,0),(5,'Asset',0,0),
    (6,'GenericAlbum',0,0),(7,'Album',6,0),(8,'Folder',6,0),(9,'Keyword',0,0);
CREATE TABLE ZASSET (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZUUID VARCHAR, ZDIRECTORY VARCHAR,
    ZFILENAME VARCHAR, ZKIND INTEGER, ZDATECREATED TIMESTAMP, ZWIDTH INTEGER, ZHEIGHT INTEGER,
    ZFAVORITE INTEGER, ZHIDDEN INTEGER, ZTRASHEDSTATE INTEGER, ZSAVEDASSETTYPE INTEGER,
    ZLATITUDE FLOAT, ZLONGITUDE FLOAT, ZUNIFORMTYPEIDENTIFIER VARCHAR);
CREATE TABLE ZASSETDESCRIPTION (Z_PK INTEGER PRIMARY KEY, ZASSETATTRIBUTES INTEGER, ZLONGDESCRIPTION VARCHAR);
CREATE TABLE ZADDITIONALASSETATTRIBUTES (Z_PK INTEGER PRIMARY KEY, ZASSET INTEGER,
    ZASSETDESCRIPTION INTEGER, ZORIGINALFILENAME VARCHAR, ZTITLE VARCHAR, ZTIMEZONEOFFSET INTEGER);
CREATE TABLE ZEXTENDEDATTRIBUTES (Z_PK INTEGER PRIMARY KEY, ZASSET INTEGER, ZISO INTEGER,
    ZAPERTURE FLOAT, ZSHUTTERSPEED FLOAT, ZFOCALLENGTH FLOAT, ZLENSMODEL VARCHAR,
    ZCAMERAMAKE VARCHAR, ZCAMERAMODEL VARCHAR, ZTIMEZONEOFFSET INTEGER, ZTIMEZONENAME VARCHAR);
CREATE TABLE ZKEYWORD (Z_PK INTEGER PRIMARY KEY, ZTITLE VARCHAR);
INSERT INTO ZKEYWORD VALUES (40,'beach');
CREATE TABLE Z_2KEYWORDS (Z_2ASSETATTRIBUTES INTEGER, Z_9KEYWORDS INTEGER);
CREATE TABLE ZGENERICALBUM (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZUUID VARCHAR, ZTITLE VARCHAR,
    ZKIND INTEGER, ZTRASHEDSTATE INTEGER, ZPARENTFOLDER INTEGER);
INSERT INTO ZGENERICALBUM VALUES (50,8,'ROOT',NULL,3999,0,NULL),(53,7,'AL-TRIPS','Trips',2,0,50);
CREATE TABLE Z_7ASSETS (Z_7ALBUMS INTEGER, Z_5ASSETS INTEGER, Z_FOK_5ASSETS INTEGER);
"""


def sips(source, to, kind, edge=None):
    os.makedirs(os.path.dirname(to), exist_ok=True)
    size = ["-Z", str(edge)] if edge else []
    subprocess.run(["sips", "-s", "format", kind, *size, source, "--out", to], check=True, capture_output=True)


def previews(source, uuid):
    """Photos' own pictures of a photo: a small one and a larger one."""
    shelf = uuid[0]
    sips(source, os.path.join(OUT, "resources", "derivatives", "masters", shelf, f"{uuid}_4_5005_c.jpeg"), "jpeg", 540)
    sips(source, os.path.join(OUT, "resources", "derivatives", shelf, f"{uuid}_1_105_c.jpeg"), "jpeg", 1084)


def asset(db, pk, uuid, ending, kind, uti, name, width=3000, height=2000, title=None, favorite=0):
    db.execute(
        "INSERT INTO ZASSET VALUES (?,5,?,?,?,?,?,?,?,?,0,0,6,-180.0,-180.0,?)",
        (pk, uuid, uuid[0], f"{uuid}.{ending}", kind, 800000000.0 + pk * 60, width, height, favorite, uti),
    )
    db.execute("INSERT INTO ZADDITIONALASSETATTRIBUTES VALUES (?,?,NULL,?,?,0)", (pk * 10, pk, name, title))


def publish(db):
    """Copy the database out while it is still open, so its journal goes with it."""
    db.commit()
    os.makedirs(os.path.join(OUT, "database"), exist_ok=True)
    for file in ("Photos.sqlite", "Photos.sqlite-wal"):
        shutil.copyfile(os.path.join(WORK, file), os.path.join(OUT, "database", file))
    files = []
    for folder, _, names in os.walk(OUT):
        for name in names:
            if name != "listing.json":
                files.append(os.path.relpath(os.path.join(folder, name), OUT))
    with open(os.path.join(OUT, "listing.json"), "w") as listing:
        json.dump({"name": NAME, "files": sorted(files)}, listing, indent=1)
    journal = os.path.getsize(os.path.join(OUT, "database", "Photos.sqlite-wal"))
    print(f"{len(files)} files in {os.path.normpath(OUT)}, {journal} bytes of journal")


def original(uuid, ending):
    return os.path.join(OUT, "originals", uuid[0], f"{uuid}.{ending}")


def make():
    shutil.rmtree(WORK, ignore_errors=True)
    shutil.rmtree(OUT, ignore_errors=True)
    os.makedirs(WORK)
    db = sqlite3.connect(os.path.join(WORK, "Photos.sqlite"))
    db.executescript(SCHEMA)

    raws = sorted(name for name in os.listdir(SAMPLES) if name.lower().endswith(".nef")) if os.path.isdir(SAMPLES) else []
    if not raws:
        sys.exit(f"No NEF in {SAMPLES}: set RAW_SAMPLES to a folder that has one.")
    raw = os.path.join(SAMPLES, raws[0])

    # A RAW, with Photos' previews of it.
    os.makedirs(os.path.dirname(original(RAW, "nef")), exist_ok=True)
    shutil.copyfile(raw, original(RAW, "nef"))
    previews(raw, RAW)
    asset(db, 1, RAW, "nef", 0, "com.nikon.raw-image", "DSC_0001.NEF", 6016, 4016, "Sunset", 1)
    db.execute("INSERT INTO Z_2KEYWORDS VALUES (10,40)")
    db.execute("INSERT INTO ZEXTENDEDATTRIBUTES VALUES (20,1,200,5.6,0.004,50.0,'50mm f/1.8','NIKON CORPORATION','NIKON D600',0,'GMT')")

    # A JPEG, with previews.
    second = os.path.join(SAMPLES, raws[1 % len(raws)])
    sips(second, original(JPEG, "jpeg"), "jpeg", 3000)
    previews(second, JPEG)
    asset(db, 2, JPEG, "jpeg", 0, "public.jpeg", "IMG_0002.JPG")

    # A PNG Photos has made no previews of: its thumbnail has to come from the original.
    third = os.path.join(SAMPLES, raws[2 % len(raws)])
    sips(third, original(PNG, "png"), "png", 1200)
    asset(db, 3, PNG, "png", 0, "public.png", "Screenshot.png", 1200, 801)

    # An HEIC, which the page can't decode: Photos' preview is all it shows of it.
    sips(second, original(HEIC, "heic"), "heic", 2000)
    previews(second, HEIC)
    asset(db, 4, HEIC, "heic", 0, "public.heic", "IMG_0004.HEIC", 2000, 1335)

    # A video, which is not brought in.
    os.makedirs(os.path.dirname(original(VIDEO, "mov")), exist_ok=True)
    with open(original(VIDEO, "mov"), "wb") as video:
        video.write(b"not really a video")
    asset(db, 5, VIDEO, "mov", 1, "com.apple.quicktime-movie", "IMG_0005.MOV", 1920, 1080)

    db.execute("INSERT INTO Z_7ASSETS VALUES (53,1,1),(53,2,2)")
    publish(db)
    db.close()


def change():
    db = sqlite3.connect(os.path.join(WORK, "Photos.sqlite"))
    db.execute("PRAGMA wal_autocheckpoint = 0")
    os.makedirs(os.path.dirname(original(ADDED, "jpeg")), exist_ok=True)
    shutil.copyfile(original(JPEG, "jpeg"), original(ADDED, "jpeg"))
    previews(original(JPEG, "jpeg"), ADDED)
    asset(db, 6, ADDED, "jpeg", 0, "public.jpeg", "IMG_0006.JPG")
    db.execute("INSERT INTO Z_7ASSETS VALUES (53,6,3)")
    db.execute("UPDATE ZASSET SET ZTRASHEDSTATE = 1 WHERE ZUUID = ?", (PNG,))
    db.execute("UPDATE ZGENERICALBUM SET ZTITLE = 'Journeys' WHERE ZUUID = 'AL-TRIPS'")
    publish(db)
    db.close()


def many(count):
    """Rows for `count` more photos, with no files behind them: for how a large library reads."""
    db = sqlite3.connect(os.path.join(WORK, "Photos.sqlite"))
    db.execute("PRAGMA wal_autocheckpoint = 0")
    for n in range(count):
        asset(db, 1000 + n, f"{n % 16:X}0000000-AAAA-4000-8000-{n:012d}", "nef", 0, "com.nikon.raw-image", f"DSC_{n:05d}.NEF", 6016, 4016)
        db.execute("INSERT INTO ZEXTENDEDATTRIBUTES VALUES (?,?,200,5.6,0.004,50.0,'50mm f/1.8','NIKON CORPORATION','NIKON D600',0,'GMT')", (2000 + n, 1000 + n))
    publish(db)
    db.close()


if __name__ == "__main__":
    if sys.argv[1:] == ["change"]:
        change()
    elif sys.argv[1:2] == ["many"]:
        many(int(sys.argv[2]))
    else:
        make()
