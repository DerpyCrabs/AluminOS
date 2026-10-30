#!/usr/bin/env python3
"""Inline the built shell module and style into one owned load_html document."""
from pathlib import Path
import re
import sys
root=Path(sys.argv[1]).resolve();output=Path(sys.argv[2])
text=(root/'index.html').read_text()
def script(match):
 path=root/match[1].lstrip('/')
 if not path.resolve().is_relative_to(root):raise ValueError('asset escapes bundle')
 code=path.read_text().replace('</script','<\\/script')
 return '<script type="module">'+code+'</script>'
def style(match):
 path=root/match[1].lstrip('/')
 if not path.resolve().is_relative_to(root):raise ValueError('asset escapes bundle')
 return '<style>'+path.read_text().replace('</style','<\\/style')+'</style>'
text=re.sub(r'<script[^>]+src="([^"]+)"[^>]*></script>',script,text)
text=re.sub(r'<link[^>]+href="([^"]+\.css)"[^>]*>',style,text)
output.write_text(text)
