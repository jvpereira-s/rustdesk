"""Aplica uma marca (pcremoto; cibox, medal, cross e central ficaram como histórico) na árvore do RustDesk, antes da compilação.

    python marcas/aplicar.py cibox            # troca ícones, logos e textos do executável
    python marcas/aplicar.py cibox --env      # e imprime RD_MARCA_CONFIG=... para o $GITHUB_ENV

Os arquivos de cada marca vêm do projeto acesso-remoto (ferramentas/gerar-marcas.py e
ferramentas/assinar-marcas.mjs) e ficam em marcas/<marca>/:

    marca.json   nome visível ("Cibox Remoto") e interno ("CiboxRemoto")
    custom.txt   configuração assinada: nome, servidor, chave pública do servidor, opções
    gerado/      icon.ico, tray-icon.ico, PNGs, logo_light/dark.png, icon.svg

A configuração entra no executável pela variável RD_MARCA_CONFIG (src/common.rs,
load_custom_client), então a cópia instalada não depende de um custom.txt ao lado.
"""
import json
import os
import re
import shutil
import sys

RAIZ = os.path.abspath(os.path.join(os.path.dirname(__file__), '..'))
# valor entre aspas numa linha, sem atravessar o fim da linha (os .toml usam CRLF)
VALOR = '"[^"\\r\\n]*"'


def caminho(*p):
    return os.path.join(RAIZ, *p)


def copiar(origem, *destinos):
    for d in destinos:
        os.makedirs(os.path.dirname(caminho(d)), exist_ok=True)
        shutil.copyfile(origem, caminho(d))


def trocar(arquivo, pares):
    with open(caminho(arquivo), encoding='utf-8', newline='') as f:
        s = f.read()
    for padrao, novo in pares:
        # conta ocorrências (não "mudou?"): rodar de novo sobre a árvore já trocada é válido
        s, n = re.subn(padrao, lambda _m: novo, s, flags=re.M)
        if n == 0:
            raise SystemExit(f'{arquivo}: padrao nao encontrado: {padrao}')
    with open(caminho(arquivo), 'w', encoding='utf-8', newline='') as f:
        f.write(s)


def aplicar(marca):
    pasta = caminho('marcas', marca)
    with open(os.path.join(pasta, 'marca.json'), encoding='utf-8') as f:
        m = json.load(f)
    nome, interno = m['nome'], m['interno']

    def g(n):
        return os.path.join(pasta, 'gerado', n)

    # ícones do executável, da bandeja, do instalador portátil e dos atalhos
    copiar(g('icon.ico'), 'res/icon.ico', 'flutter/windows/runner/resources/app_icon.ico',
           'flutter/assets/icon.ico')
    copiar(g('tray-icon.ico'), 'res/tray-icon.ico')
    copiar(g('icon.png'), 'res/icon.png', 'flutter/assets/icon.png')
    for n in ['32x32.png', '64x64.png', '128x128.png', '128x128@2x.png']:
        copiar(g(n), f'res/{n}')
    copiar(g('icon.svg'), 'flutter/assets/icon.svg')
    # logo da tela principal (common.dart: assets/logo_light.png, logo_dark.png, logo.png)
    for n in ['logo.png', 'logo_light.png', 'logo_dark.png']:
        copiar(g(n), f'flutter/assets/{n}')
    # simbolos pequenos das empresas (PCRemoto-<Empresa>.exe; src/empresa.rs e desktop_home_page)
    for e in ['cibox', 'medal', 'cross']:
        copiar(caminho('marcas', 'empresas', f'{e}.png'), f'flutter/assets/empresa-{e}.png')

    empresa = nome.replace(' Remoto', '')
    descricao = f'{nome} - acesso remoto'
    direitos = f'{empresa}. Baseado no RustDesk (AGPL-3.0), codigo em github.com/jvpereira-s/rustdesk'

    def rc(campo, valor):
        return (r'VALUE "%s", "[^"]*" "\\0"' % campo, f'VALUE "{campo}", "{valor}" "\\0"')

    trocar('flutter/windows/runner/Runner.rc', [
        rc('CompanyName', empresa),
        rc('FileDescription', descricao),
        rc('InternalName', interno),
        rc('LegalCopyright', direitos),
        rc('OriginalFilename', f'{interno}.exe'),
        rc('ProductName', nome),
    ])

    def toml(campo, valor):
        return (f'^{campo} = {VALOR}', f'{campo} = "{valor}"')

    for arq in ['Cargo.toml', 'libs/portable/Cargo.toml']:
        trocar(arq, [
            toml('LegalCopyright', direitos),
            toml('ProductName', nome),
            toml('FileDescription', descricao),
            toml('OriginalFilename', f'{interno}.exe'),
        ])

    with open(os.path.join(pasta, 'custom.txt'), encoding='utf-8') as f:
        config = f.read().strip()
    if not re.fullmatch(r'[A-Za-z0-9+/=]+', config):
        raise SystemExit('custom.txt invalido')
    return nome, interno, config


if __name__ == '__main__':
    if len(sys.argv) < 2 or sys.argv[1] not in ('pcremoto', 'cibox', 'medal', 'cross', 'central'):
        raise SystemExit(__doc__)
    nome, interno, config = aplicar(sys.argv[1])
    if '--env' in sys.argv:
        print(f'RD_MARCA_CONFIG={config}')
        print(f'MARCA_NOME={nome}')
        print(f'MARCA_INTERNO={interno}')
    else:
        print(f'{sys.argv[1]}: {nome} ({interno}) aplicada')
