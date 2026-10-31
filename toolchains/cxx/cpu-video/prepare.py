#!/usr/bin/env python3
"""Compile one CPU presentation source port in a new directory; no packaging."""
import argparse
import hashlib
import json
from pathlib import Path
import shlex
import shutil
import subprocess

SOURCE = 'd9c5055df97e76b5dad302db4064928f2e14d1248ee8f9652f0f9ce11a001740'
COMPILER = '4060e277c6c20c389669d58a15505ba6e663c358020a0a32700a63b9169173c1'
RELATIVE = 'Libraries/LibGfx/ImmutableBitmap.cpp'

def validate_target(command, target):
    assert target in ('aarch64', 'x86_64')
    assert [flag for flag in command if flag.startswith('--target=')] == [f'--target={target}-unknown-aluminos']
    required = ('-march=armv8-a',) if target == 'aarch64' else ('-mno-red-zone', '-mcmodel=kernel', '-march=x86-64')
    assert all(flag in command for flag in required), 'pinned target ABI flags missing'
    assert '-DSK_GANESH' not in command and '-ffreestanding' in command


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def transform(text):
    include = '#include <LibGfx/ImmutableBitmap.h>'
    assert text.count(include) == 1
    text = text.replace(include, '#include <LibGfx/Bitmap.h>\n#include <LibGfx/CPUPresentation.h>\n' + include)
    include = '#include <core/SkYUVAPixmaps.h>'
    assert text.count(include) == 1
    text = text.replace(include, include + '\n#include <effects/SkColorMatrix.h>')
    signature = 'ErrorOr<NonnullRefPtr<ImmutableBitmap>> ImmutableBitmap::create_from_yuv(NonnullOwnPtr<YUVData> yuv_data)\n{'
    assert text.count(signature) == 1
    text = text.replace(signature, '''static sk_sp<SkColorSpace> color_space_from_cicp(Media::CodingIndependentCodePoints const&);

''' + signature + '''
#ifndef SK_GANESH
    // CPU-only presentation port. Decoding, timestamps and frame ownership are
    // unchanged; materialize a regular raster image before CPU display-list use.
    auto size = yuv_data->size();
    auto const& pixmaps = yuv_data->skia_yuva_pixmaps();
    if (size.is_empty() || !pixmaps.isValid() || pixmaps.numPlanes() != 3)
        return Error::from_string_literal("Invalid CPU YUV planes");
    auto subsampling = yuv_data->subsampling();
    auto uv_size = subsampling.subsampled_size(size);
    bool wide = yuv_data->bit_depth() > 8;
    Details::CPUYUVPlane planes[3];
    for (int i = 0; i < 3; ++i) {
        auto const& plane = pixmaps.plane(i);
        auto expected_size = i == 0 ? size : uv_size;
        auto expected_type = wide ? kA16_unorm_SkColorType : kAlpha_8_SkColorType;
        if (!plane.addr() || plane.width() != expected_size.width() || plane.height() != expected_size.height()
            || plane.colorType() != expected_type || plane.rowBytes() < static_cast<size_t>(plane.width()) * (wide ? 2 : 1))
            return Error::from_string_literal("Unsupported CPU YUV plane layout");
        planes[i] = { static_cast<u8 const*>(plane.addr()), plane.rowBytes(), plane.width(), plane.height(), wide };
    }
    float matrix[20];
    SkColorMatrix::YUVtoRGB(pixmaps.yuvaInfo().yuvColorSpace()).getRowMajor(matrix);
    auto bitmap = TRY(Bitmap::create(BitmapFormat::BGRA8888, AlphaType::Premultiplied, size));
    for (int y = 0; y < size.height(); ++y) {
        for (int x = 0; x < size.width(); ++x) {
            u8 rgb[3];
            Details::cpu_yuv_rgb(planes, matrix, subsampling.x(), subsampling.y(), x, y, rgb);
            bitmap->set_pixel(x, y, Color(rgb[0], rgb[1], rgb[2]));
        }
    }
    ColorSpace color_space;
    color_space.color_space<sk_sp<SkColorSpace>>() = color_space_from_cicp(yuv_data->cicp());
    return create(move(bitmap), move(color_space));
#else''')
    marker = '\n#ifdef SK_GANESH\nstatic sk_sp<SkColorSpace> color_space_from_cicp'
    assert text.count(marker) == 1
    text = text.replace(marker, '\nstatic sk_sp<SkColorSpace> color_space_from_cicp')
    marker = '\n#endif\n\nbool ImmutableBitmap::ensure_sk_image'
    assert text.count(marker) == 1
    text = text.replace(marker, '\n\nbool ImmutableBitmap::ensure_sk_image')
    marker = '\n}\n\nstatic sk_sp<SkColorSpace> color_space_from_cicp(Media::CodingIndependentCodePoints const& cicp)\n{'
    assert text.count(marker) == 1
    text = text.replace(marker, '\n#endif\n}\n\nstatic sk_sp<SkColorSpace> color_space_from_cicp(Media::CodingIndependentCodePoints const& cicp)\n{')
    return text


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('sdk', type=Path)
    parser.add_argument('output', type=Path)
    parser.add_argument('--target', choices=('aarch64','x86_64'), default='aarch64')
    args = parser.parse_args()
    sdk = args.sdk.resolve(strict=True)
    work = sdk / 'work' if args.target == 'aarch64' else sdk
    source = work / 'native-source/ladybird' / RELATIVE
    database = work / f'build/{args.target}-browser/compile_commands.json'
    assert sha(source) == SOURCE, 'pinned source mismatch'
    records = [r for r in json.loads(database.read_text()) if Path(r['file']) == source]
    assert len(records) == 1
    record = records[0]
    command = shlex.split(record['command'])
    assert sha(Path(command[0])) == COMPILER
    validate_target(command, args.target)
    output = args.output.resolve()
    assert not output.exists() and not output.is_relative_to(sdk)
    output.mkdir(parents=True)
    recipe = Path(__file__).resolve().parent
    shutil.copytree(recipe, output / 'recipe')
    overlay = output / 'include/LibGfx'
    overlay.mkdir(parents=True)
    shutil.copyfile(recipe / 'CPUPresentation.h', overlay / 'CPUPresentation.h')
    transformed = output / 'ImmutableBitmap.cpp'
    transformed.write_text(transform(source.read_text()))
    command[command.index('-c') + 1] = str(transformed)
    command[command.index('-o') + 1] = str(output / 'ImmutableBitmap.cpp.o')
    command.insert(1, '-I' + str(output / 'include'))
    provenance = dict(architecture=args.target, source=str(source), source_sha256=SOURCE, transformed_sha256=sha(transformed),
                      compiler_sha256=COMPILER, database_sha256=sha(database), original_command=record,
                      command=command, header_sha256=sha(overlay / 'CPUPresentation.h'),
                      recipe={p.name: sha(p) for p in recipe.iterdir() if p.is_file()},
                      packaged=False, accepted=False)
    (output / 'compile.json').write_text(json.dumps(provenance, indent=2) + '\n')
    with (output / 'compile.log').open('w') as log:
        subprocess.run(command, cwd=record['directory'], stdout=log, stderr=subprocess.STDOUT, check=True)
    assert sha(source) == SOURCE, 'original source changed'
    provenance['object_sha256'] = sha(output / 'ImmutableBitmap.cpp.o')
    (output / 'compile.json').write_text(json.dumps(provenance, indent=2) + '\n')
    print(provenance['object_sha256'])


if __name__ == '__main__':
    main()
