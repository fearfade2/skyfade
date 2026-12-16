#!/usr/bin/env python3
"""Offline release step. Repack pinned, unmodified Vosk data; never import a wheel."""
import argparse
from hashlib import sha256
from pathlib import Path, PurePosixPath
from tempfile import TemporaryDirectory
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

MODEL = "vosk-model-small-ru-0.22"
MODEL_SHA = "961d5ff98a17f4aa6de69864d0aa71fa5bac682301d2b5d17a3f24c5c99a46d4"
WHEELS = {
    "linux": (
        "vosk-0.3.45-py3-none-manylinux_2_12_x86_64.manylinux2010_x86_64.whl",
        "25e025093c4399d7278f543568ed8cc5460ac3a4bf48c23673ace1e25d26619f",
        ["libvosk.so"],
    ),
    "windows": (
        "vosk-0.3.45-py3-none-win_amd64.whl",
        "6994ddc68556c7e5730c3b6f6bad13320e3519b13ce3ed2aa25a86724e7c10ac",
        ["libvosk.dll", "libstdc++-6.dll", "libgcc_s_seh-1.dll", "libwinpthread-1.dll"],
    ),
}
NOTICES = [
    "Vosk-Apache-2.0", "Kaldi-Vosk", "OpenFst-Apache-2.0", "OpenBLAS-BSD",
    "CLAPACK-COPYING", "CLAPACK-f2c",
]
WINDOWS_NOTICES = ["GCC-Runtime-Exception-3.1", "GPL-3.0", "WinPthreads-License"]
HERE = Path(__file__).resolve().parent


def digest(path):
    h = sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def readme(platform, wheel, wheel_sha):
    system = {
        "linux": "Linux x86-64: нужен вход ALSA по умолчанию и libasound.so.2.",
        "windows": "Windows x64: используйте локальный путь, например C:\\skyfade. Разрешите микрофон для классических приложений.",
    }[platform]
    text = f"""skyfade · Голосовой пакет RU · {platform} x64
{system}

1. Закройте приложение. Распакуйте папку voice целиком рядом с программой skyfade (Windows: skyfade.exe).
   Не смешивайте пакеты разных версий или ОС и не меняйте вложенные файлы.
2. Запустите приложение без --demo. Нажмите «Микрофон» и скажите «напиши доброе утро».
   До 6 секунд записи, затем локальное распознавание. Сначала проверьте текст.
   Слова не подтверждают действия. Запись включается только по кнопке.
3. Чтобы убрать пакет, закройте приложение и удалите папку voice.
   Ручной ввод продолжит работать.

Установка не требует Python, облачного сервиса или отдельного загрузчика.
Приложение не записывает звук в файл. Для отмены записи нажмите «Отменить».
Дополнительные инструкции и ограничения: docs/VOICE.md в архиве приложения.

Unmodified third-party components; only directory layout and packaging changed.
Vosk API 0.3.45 and small Russian model 0.22 — Alpha Cephei, Apache 2.0.
https://alphacephei.com/vosk/models
https://alphacephei.com/vosk/models/{MODEL}.zip
SHA-256 {MODEL_SHA}
https://pypi.org/project/vosk/0.3.45/#files
{wheel}
SHA-256 {wheel_sha}
https://github.com/alphacep/vosk-api/tree/v0.3.45
https://github.com/alphacep/vosk-api/tree/v0.3.45/travis

Included in the native Vosk runtime:
https://github.com/alphacep/kaldi (vosk and vosk-android branches)
https://github.com/alphacep/openfst
https://github.com/OpenMathLib/OpenBLAS/tree/v0.3.20
https://github.com/alphacep/clapack/tree/v3.2.1 (including f2c)
Original license notices in LICENSES/. SHA256SUMS covers the extracted files.
"""
    if platform == "windows":
        text += """
The original Vosk DLL is distributed with its linked MinGW-w64 runtime.
No standalone compiler or SDK. libgcc and libstdc++: GNU GPL v3 with the
GCC Runtime Library Exception 3.1. Winpthreads: see WinPthreads-License.txt.
Upstream Windows build uses Debian 11 GCC/MinGW-w64:
https://github.com/alphacep/vosk-api/blob/v0.3.45/travis/Dockerfile.win
https://sources.debian.org/src/gcc-mingw-w64/
https://sources.debian.org/src/gcc-10/
https://github.com/mingw-w64/mingw-w64/tree/v8.0.0/mingw-w64-libraries/winpthreads
"""
    return text.encode("utf-8")


def pack(platform, source, output):
    wheel_name, wheel_sha, runtime = WHEELS[platform]
    model = source / (MODEL + ".zip")
    wheel = source / wheel_name
    for path, expected in [(model, MODEL_SHA), (wheel, wheel_sha)]:
        if digest(path) != expected:
            raise ValueError(f"{path.name}: SHA-256 mismatch; refusing to package")

    output.mkdir(parents=True, exist_ok=True)
    name = f"skyfade-voice-{platform}-x64-ru.zip"
    final = output / name
    with TemporaryDirectory(dir=output) as temp:
        archive = Path(temp) / name
        hashes = {}
        with ZipFile(archive, "w") as out:

            def put(rel, data):
                relpath = PurePosixPath(rel)
                if rel in hashes or relpath.is_absolute() or ".." in relpath.parts or "\\" in rel:
                    raise ValueError("Invalid archive entry")
                info = ZipInfo(f"voice/{rel}", date_time=(2026, 1, 1, 0, 0, 0))
                info.create_system = 3
                info.external_attr = 0o100644 << 16
                out.writestr(info, data, compress_type=ZIP_DEFLATED, compresslevel=9)
                hashes[rel] = sha256(data).hexdigest()

            with ZipFile(model) as src:
                for entry in sorted(src.namelist()):
                    if not entry.endswith("/"):
                        rel = PurePosixPath(entry).relative_to(MODEL).as_posix()
                        put(f"model/{rel}", src.read(entry))
            if len(hashes) != 14:
                raise ValueError("Unexpected number of model files")
            with ZipFile(wheel) as src:
                for lib in runtime:
                    put(lib, src.read("vosk/" + lib))
            notices = NOTICES + (WINDOWS_NOTICES if platform == "windows" else [])
            for item in notices:
                filename = f"{item}.txt"
                put(f"LICENSES/{filename}", (HERE / "voice-notices" / filename).read_bytes())
            put("README.txt", readme(platform, wheel_name, wheel_sha))
            manifest = "".join(f"{h}  {n}\n" for n, h in sorted(hashes.items()))
            put("SHA256SUMS", manifest.encode("ascii"))

        with ZipFile(archive) as built:
            for rel, expected in hashes.items():
                if sha256(built.read("voice/" + rel)).hexdigest() != expected:
                    raise ValueError(f"Bad output: {rel}")
        if final.exists():
            if digest(final) != digest(archive):
                raise FileExistsError(f"Not overwriting {final}; choose an empty output folder")
        else:
            archive.rename(final)
    print(f"{digest(final)}  {name}  ({final.stat().st_size} bytes)")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("platform", choices=[*WHEELS, "all"])
    cli.add_argument("input", type=Path, help="directory with official Vosk .zip and .whl files")
    cli.add_argument("output", type=Path, help="directory for generated voice ZIPs")
    args = cli.parse_args()
    for target in WHEELS if args.platform == "all" else [args.platform]:
        pack(target, args.input, args.output)
