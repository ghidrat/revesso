"""Gera todos os arquivos da marca a partir de uma geometria só.

    python marca/gerar.py

Precisa de Pillow e fontTools. As mesmas formas estão em crates/app/src/brand.rs.
"""
from pathlib import Path

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).parent
ASSETS = HERE.parent / "crates/app/assets"
INK, GROUND = "#fafafa", "#0a0a0a"
LINE = "Todo código de IA tem um avesso."

# Num quadrado de 64: o bloco com o R virado recortado, em três triângulos, e o R.
PIECES = [
    [(4, 4), (18, 4), (4, 18)],
    [(4, 18), (18, 32), (4, 60)],
    [(18, 60), (32, 34), (32, 60)],
    [(32, 4), (46, 4), (60, 18), (46, 32), (60, 60), (46, 60), (32, 34)],
]


def shapes(x=0, y=0, side=64, color=INK):
    k = side / 64
    return "".join(
        '<polygon points="%s" fill="%s"/>'
        % (" ".join(f"{x + a * k:g},{y + b * k:g}" for a, b in piece), color)
        for piece in PIECES
    )


def svg(name, width, height, body):
    text = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:g} {height:g}" '
        f'role="img" aria-label="Revesso">{body}</svg>\n'
    )
    (HERE / name).write_text(text, encoding="utf-8")


def word(x, baseline, size, color):
    """O nome em curvas, para não depender da fonte instalada."""
    font = instantiateVariableFont(TTFont(ASSETS / "Inter.ttf"), {"wght": 600})
    glyphs, cmap, k = font.getGlyphSet(), font.getBestCmap(), size / font["head"].unitsPerEm
    out = SVGPathPen(glyphs, ntos=lambda v: f"{v:.2f}".rstrip("0").rstrip("."))
    for char in "revesso":
        glyph = cmap[ord(char)]
        glyphs[glyph].draw(TransformPen(out, (k, 0, 0, -k, x, baseline)))
        x += glyphs[glyph].width * k - size * 0.02
    return f'<path d="{out.getCommands()}" fill="{color}"/>', x


def tile(side):
    """O ícone do aplicativo. Nos tamanhos pequenos a marca ocupa mais do quadro."""
    k = 8
    big = Image.new("RGBA", (side * k, side * k))
    draw = ImageDraw.Draw(big)
    draw.rounded_rectangle([0, 0, side * k - 1, side * k - 1], side * k * 0.2, GROUND)
    # Tamanho par e inteiro: a divisa entre frente e avesso cai entre dois pixels.
    mark = {16: 14, 20: 16, 24: 18, 32: 24}.get(side, round(side * 0.34) * 2)
    unit, start = mark * k / 64, (side - mark) * k / 2
    for piece in PIECES:
        draw.polygon([(start + x * unit, start + y * unit) for x, y in piece], INK)
    return big.resize((side, side), Image.LANCZOS)


def main():
    svg("marca-clara.svg", 64, 64, shapes(color=INK))
    svg("marca-escura.svg", 64, 64, shapes(color=GROUND))
    for name, color in (("logo-claro.svg", INK), ("logo-escuro.svg", GROUND)):
        path, end = word(78, 49, 54, color)
        svg(name, end + 2, 64, shapes(color=color) + path)

    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    tiles = [tile(side) for side in sizes]
    tiles[-1].save(
        ASSETS / "revesso.ico",
        sizes=[(side, side) for side in sizes],
        append_images=tiles[:-1],
    )
    tile(512).save(HERE / "icone-512.png")

    # A imagem que o GitHub e o LinkedIn mostram junto do link.
    k = 2
    cover = Image.new("RGB", (1280 * k, 640 * k), GROUND)
    draw = ImageDraw.Draw(cover)
    font = ImageFont.truetype(str(ASSETS / "Inter.ttf"), 1)

    def write(x, y, text, size, weight, color):
        sized = font.font_variant(size=size * k)
        sized.set_variation_by_axes([weight])
        draw.text((x * k, y * k), text, font=sized, fill=color, anchor="ls")

    for piece in PIECES:
        draw.polygon([((90 + x * 2.5) * k, (90 + y * 2.5) * k) for x, y in piece], INK)
    write(268, 202, "revesso", 92, 600, INK)
    write(100, 420, LINE, 64, 600, INK)
    write(100, 480, "A IDE que mostra o que o agente fez de verdade", 32, 400, "#a3a3a3")
    write(100, 522, "e deixa você desfazer só o que não serve.", 32, 400, "#a3a3a3")
    cover.resize((1280, 640), Image.LANCZOS).save(HERE / "capa.png", optimize=True)


main()
