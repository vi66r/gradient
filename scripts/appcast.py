#!/usr/bin/env python3
"""Adds a release to Gradient's update feed (Sparkle appcast).

Signs the ZIP with the update key, then puts it first in the feed. The key
comes from SPARKLE_PRIVATE_KEY and goes to Sparkle's sign_update on standard
input, never in arguments or files:

  /Users/rafi/Developer/devops/bin/rafi-vault run gradient --only SPARKLE_PRIVATE_KEY \
    --redact-output -- /usr/bin/python3 /Users/rafi/Developer/skooma-cat/scripts/appcast.py \
    dist/Gradient-0.2.0-mac.zip ../apps-catalog/public/gradient/appcast.xml \
    https://api.rafi.network/storage/v1/object/public/gradient-releases/Gradient-0.2.0-mac.zip

The feed is served from apps.rafi.network/gradient/appcast.xml (apps-catalog).
"""
from datetime import datetime, timezone
import os
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

SPARKLE = 'http://www.andymatuschak.org/xml-namespaces/sparkle'
ET.register_namespace('sparkle', SPARKLE)
MINIMUM_SYSTEM = '14.0'
PAGE = 'https://apps.rafi.network/gradient/'


def tag(name):
    return f'{{{SPARKLE}}}{name}'


def main():
    if len(sys.argv) != 4:
        raise SystemExit('Usage: appcast.py <Gradient-<version>-mac.zip> <appcast.xml> <download URL>')
    archive, feed, url = Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3]
    match = re.fullmatch(r'Gradient-([0-9]+(?:\.[0-9]+)*(?:-[A-Za-z0-9.]+)?)-mac\.zip', archive.name)
    if not match:
        raise SystemExit('Expected a Gradient-<version>-mac.zip release')
    version = match.group(1)
    if not url.startswith(('https://', 'http://127.0.0.1:')) or not url.endswith('/' + archive.name):
        raise SystemExit('The download URL must be HTTPS and end in the archive name')
    key = os.environ.get('SPARKLE_PRIVATE_KEY')
    if not key:
        raise SystemExit('SPARKLE_PRIVATE_KEY is not set')

    root = Path(__file__).resolve().parent.parent
    sparkle = subprocess.run([str(root / 'scripts/fetch-sparkle.sh')], check=True,
        capture_output=True, text=True).stdout.strip()
    signed = subprocess.run([f'{sparkle}/bin/sign_update', '--ed-key-file', '-', '-p', str(archive)],
        input=key, capture_output=True, text=True)
    if signed.returncode != 0:
        # sign_update's own messages never contain the key.
        raise SystemExit('sign_update failed: ' + signed.stderr.strip())
    signature = signed.stdout.strip()
    if not re.fullmatch(r'[A-Za-z0-9+/=]{80,100}', signature):
        raise SystemExit('sign_update printed something other than a signature')

    if feed.exists():
        tree = ET.parse(feed)
        channel = tree.getroot().find('channel')
    else:
        rss = ET.Element('rss', {'version': '2.0'})
        channel = ET.SubElement(rss, 'channel')
        ET.SubElement(channel, 'title').text = 'Gradient'
        ET.SubElement(channel, 'link').text = PAGE
        ET.SubElement(channel, 'description').text = 'Updates to Gradient, a native browser for macOS.'
        ET.SubElement(channel, 'language').text = 'en'
        tree = ET.ElementTree(rss)
    if any(item.findtext(tag('version')) == version for item in channel.iter('item')):
        raise SystemExit(f'{version} is already in the feed; published versions stay as they are')

    item = ET.Element('item')
    ET.SubElement(item, 'title').text = f'Gradient {version}'
    ET.SubElement(item, 'link').text = PAGE
    ET.SubElement(item, 'pubDate').text = datetime.now(timezone.utc).strftime('%a, %d %b %Y %H:%M:%S +0000')
    ET.SubElement(item, tag('version')).text = version
    ET.SubElement(item, tag('shortVersionString')).text = version
    ET.SubElement(item, tag('minimumSystemVersion')).text = MINIMUM_SYSTEM
    ET.SubElement(item, 'enclosure', {
        'url': url,
        'length': str(archive.stat().st_size),
        'type': 'application/octet-stream',
        tag('edSignature'): signature,
    })
    first = next((index for index, child in enumerate(channel) if child.tag == 'item'), len(channel))
    channel.insert(first, item)
    ET.indent(tree, '  ')
    feed.parent.mkdir(parents=True, exist_ok=True)
    tree.write(feed, encoding='utf-8', xml_declaration=True)
    print(f'Added Gradient {version} to {feed}')


if __name__ == '__main__':
    main()
