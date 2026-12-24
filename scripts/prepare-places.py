#!/usr/bin/env python3
"""Build Laika's offline map pack from Natural Earth and the GeoNames city extract.

Input directory: NE1_50M_SR_W.zip as relief.zip, the v5.1.2 Natural Earth
ne_50m_admin_0_countries and ne_50m_admin_1_states_provinces GeoJSON as
countries.json and regions.json, and GeoNames countryInfo.txt, admin1CodesASCII.txt
and cities15000.zip as countries.txt, admin.txt and cities.zip.
"""
from io import BytesIO
import json
import math
from pathlib import Path
import sys
from zipfile import ZipFile

from PIL import Image, ImageDraw, ImageEnhance

source = Path(sys.argv[1])
dest = Path(sys.argv[2])
dest.mkdir(parents=True, exist_ok=True)
countries = json.loads((source / 'countries.json').read_text())['features']
regions = json.loads((source / 'regions.json').read_text())['features']


def polygons(feature):
    geometry = feature['geometry']
    return [geometry['coordinates']] if geometry['type'] == 'Polygon' else geometry['coordinates']


def name(props):
    return props.get('name_en') or props.get('NAME_EN') or props.get('name') or props.get('NAME')


def outlines(features, regional=False):
    output = []
    for feature in features:
        props = feature['properties']
        label = name(props)
        country = (props.get('iso_a2') or props.get('ISO_A2') or props.get('adm0_a3')
                   or props.get('ADM0_A3') or '')
        if country == '-99':
            country = props.get('ISO_A2_EH', '')
        if not label:
            continue
        for polygon in polygons(feature):
            rings = [[[round(x * 1000), round(y * 1000)] for x, y, *_ in ring] for ring in polygon if len(ring) >= 4]
            if rings:
                output.append([country, label, rings])
    return output


(dest / 'outlines.json').write_text(json.dumps([outlines(countries), outlines(regions, True)], ensure_ascii=False, separators=(',', ':')))
names = {row[0]: row[4] for line in (source / 'countries.txt').read_text().splitlines()
         if not line.startswith('#') and len(row := line.split('\t')) > 4}
regions_by_code = {row[0]: row[1] for line in (source / 'admin.txt').read_text().splitlines()
                   if len(row := line.split('\t')) > 1}
with ZipFile(source / 'cities.zip') as archive, (dest / 'cities.tsv').open('w') as out:
    for line in archive.read('cities15000.txt').decode().splitlines():
        row = line.split('\t')
        if len(row) > 14:
            country = names.get(row[8], row[8])
            region = regions_by_code.get(row[8] + '.' + row[10], '')
            print(row[1], row[2], country, region, row[4], row[5], row[14], sep='\t', file=out)

width = 3072
with ZipFile(source / 'relief.zip') as archive:
    image_file = next(name for name in archive.namelist() if name.lower().endswith('.tif'))
    original = Image.open(BytesIO(archive.read(image_file))).convert('RGB').resize((width, width // 2))
result = Image.new('RGB', (width, width))
for y in range(width):
    lat = math.degrees(math.atan(math.sinh(math.pi * (1 - 2 * (y + 0.5) / width))))
    row = min(original.height - 1, max(0, int((90 - lat) / 180 * original.height)))
    result.paste(original.crop((0, row, width, row + 1)), (0, y))
result = ImageEnhance.Color(result).enhance(0.55)
draw = ImageDraw.Draw(result, 'RGBA')


def project(point):
    lon, lat = point[:2]
    lat = math.radians(max(-85.05112878, min(85.05112878, lat)))
    return ((lon + 180) / 360 * width, (1 - math.asinh(math.tan(lat)) / math.pi) / 2 * width)


for features, stroke in [(regions, (45, 58, 58, 75)), (countries, (43, 54, 53, 143))]:
    for f in features:
        for polygon in polygons(f):
            for ring in polygon:
                points = list(map(project, ring))
                for a, b in zip(points, points[1:]):
                    if abs(a[0] - b[0]) < width / 2:
                        draw.line([a, b], fill=stroke, width=1)
result.save(dest / 'world.jpg', quality=86, optimize=True)
