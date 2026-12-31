#!/usr/bin/env python3
# Copyright (C) 2026 Ilton Salvador
#
# This file is part of nestor.
#
# nestor is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License as published by
# the Free Software Foundation, either version 3 of the License, or
# (at your option) any later version.
#
# nestor is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with nestor.  If not, see <https://www.gnu.org/licenses/>.

"""Conversor offline de arquivos Nestor .eda v6 para .eda v7 (multi-abas).

Uso:
    python3 tools/convert_eda_v6_to_v7.py origem_v6.eda destino_v7.eda [--sheet-name "Nome"] [--force]

Regras de segurança:
- Abre o arquivo de origem em modo estritamente somente leitura (`mode=ro`);
- Aceita somente `.eda` v6 (`application_id = 0x45444131`, `format_version = 6`);
- Nunca sobrescreve o original nem grava sobre um destino existente sem `--force`;
- Grava em arquivo temporário no diretório de destino, executa auditoria integral de
  integridade, chaves estrangeiras, contagens, fórmulas e formatações, e só então
  move atomicamente para o destino final.
"""

from __future__ import annotations

import argparse
import json
import os
import sqlite3
import sys
import tempfile
import time
import uuid
from pathlib import Path
from typing import Any
from urllib.parse import quote

SQLITE_APP_ID = 0x45444131
REQUIRED_SOURCE_VERSION = 6
TARGET_VERSION = 7
MAX_SHEET_NAME_CHARS = 64
INVALID_SHEET_CHARS = set("!' \n\r\t") - {" "}


class ConversionError(RuntimeError):
    """Erro de validação, conversão ou auditoria."""


def validate_sheet_name(raw: str) -> str:
    trimmed = raw.strip()
    if not trimmed:
        raise ConversionError("o nome da aba não pode ficar vazio")
    if len(trimmed) > MAX_SHEET_NAME_CHARS:
        raise ConversionError(
            f"o nome da aba excede o limite de {MAX_SHEET_NAME_CHARS} caracteres"
        )
    for ch in trimmed:
        if ch in INVALID_SHEET_CHARS:
            raise ConversionError(f"o nome da aba contém caractere inválido: {ch!r}")
    return trimmed


def sanitize_default_sheet_name(raw: str | None) -> str:
    if not raw:
        return "Planilha 1"
    cleaned = "".join(
        " " if ch in ("\n", "\r", "\t") else ("" if ch in ("!", "'") else ch)
        for ch in raw
    ).strip()
    if not cleaned:
        return "Planilha 1"
    return cleaned[:MAX_SHEET_NAME_CHARS].strip() or "Planilha 1"


def open_readonly_sqlite(path: Path) -> sqlite3.Connection:
    resolved = path.resolve()
    uri = f"file:{quote(str(resolved))}?mode=ro"
    return sqlite3.connect(uri, uri=True)


def table_exists(conn: sqlite3.Connection, table_name: str) -> bool:
    row = conn.execute(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
        (table_name,),
    ).fetchone()
    return row is not None


def create_v7_schema(conn: sqlite3.Connection) -> None:
    conn.executescript(
        f"""
        PRAGMA application_id = {SQLITE_APP_ID};
        PRAGMA page_size = 8192;
        PRAGMA journal_mode = OFF;
        PRAGMA synchronous = OFF;
        PRAGMA temp_store = MEMORY;
        PRAGMA foreign_keys = ON;

        CREATE TABLE document_meta (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            document_id BLOB NOT NULL,
            format_version INTEGER NOT NULL,
            min_reader_version INTEGER NOT NULL,
            min_writer_version INTEGER NOT NULL,
            revision INTEGER NOT NULL DEFAULT 1,
            mode TEXT NOT NULL,
            title TEXT NOT NULL,
            active_sheet_seq INTEGER NOT NULL,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE TABLE document_capabilities (
            name TEXT PRIMARY KEY,
            min_version INTEGER NOT NULL,
            required_for_read INTEGER NOT NULL,
            required_for_write INTEGER NOT NULL
        );

        CREATE TABLE format_pool (
            id INTEGER PRIMARY KEY,
            format_json TEXT NOT NULL UNIQUE
        );

        CREATE TABLE custom_formats (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL,
            canonical TEXT NOT NULL
        );

        CREATE TABLE sheets (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL,
            position INTEGER NOT NULL,
            sheet_kind TEXT NOT NULL DEFAULT 'data',
            kind_config_json TEXT,
            color_rgba INTEGER,
            icon_key TEXT,
            root_type_seq INTEGER,
            record_count INTEGER NOT NULL DEFAULT 0,
            data_revision INTEGER NOT NULL DEFAULT 1,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );

        CREATE TABLE record_types (
            seq INTEGER PRIMARY KEY,
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL
        );

        CREATE TABLE fields (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            name TEXT NOT NULL,
            kind INTEGER NOT NULL,
            scalar_kind INTEGER,
            item_type_seq INTEGER REFERENCES record_types(seq),
            format_id INTEGER REFERENCES format_pool(id),
            width REAL,
            list_options_json TEXT,
            formula_canonical TEXT,
            unique_policy TEXT,
            unique_scope TEXT
        );

        CREATE TABLE column_groups (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            fields_seq_json TEXT NOT NULL,
            summary_on_left INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE conditional_formats (
            id BLOB PRIMARY KEY,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            priority INTEGER NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            stop_if_true INTEGER NOT NULL DEFAULT 0,
            scope TEXT NOT NULL DEFAULT 'block',
            respect_filter INTEGER NOT NULL DEFAULT 1,
            rule_json TEXT NOT NULL
        );

        CREATE TABLE block_charts (
            id BLOB PRIMARY KEY,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            position INTEGER NOT NULL,
            title TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            width_px INTEGER NOT NULL DEFAULT 220,
            kind_json TEXT NOT NULL
        );

        CREATE TABLE cross_sheet_deps (
            target_sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            target_field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            source_sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            source_type_seq INTEGER NOT NULL REFERENCES record_types(seq) ON DELETE CASCADE,
            source_field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            PRIMARY KEY (target_sheet_seq, target_field_seq, source_sheet_seq, source_type_seq, source_field_seq)
        ) WITHOUT ROWID;

        CREATE TABLE records (
            seq INTEGER PRIMARY KEY,
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq),
            parent_seq INTEGER REFERENCES records(seq) ON DELETE CASCADE,
            parent_field_seq INTEGER REFERENCES fields(seq),
            position INTEGER NOT NULL,
            updated_rev INTEGER NOT NULL DEFAULT 1
        );

        CREATE TABLE scalar_values (
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            value_kind INTEGER NOT NULL,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (sheet_seq, rec_seq, field_seq)
        ) WITHOUT ROWID;

        CREATE TABLE cell_formats (
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            format_id INTEGER NOT NULL REFERENCES format_pool(id),
            PRIMARY KEY (sheet_seq, rec_seq, field_seq)
        ) WITHOUT ROWID;

        CREATE TABLE cell_overrides (
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            override_kind INTEGER NOT NULL,
            value_kind INTEGER,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (sheet_seq, rec_seq, field_seq)
        ) WITHOUT ROWID;

        CREATE TABLE sheet_views (
            id BLOB PRIMARY KEY,
            sheet_seq INTEGER NOT NULL REFERENCES sheets(seq) ON DELETE CASCADE,
            name TEXT NOT NULL,
            position INTEGER NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            view_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            UNIQUE (sheet_seq, name)
        );

        CREATE TABLE perfis_importacao (
            id TEXT PRIMARY KEY,
            nome TEXT NOT NULL UNIQUE,
            tipo TEXT NOT NULL,
            sheet_uuid BLOB,
            bloco_destino TEXT NOT NULL,
            criado_em TEXT NOT NULL,
            atualizado_em TEXT NOT NULL,
            versao_formato INTEGER NOT NULL,
            config TEXT NOT NULL
        );

        CREATE TABLE historico_importacoes (
            id TEXT PRIMARY KEY,
            ocorrido_em TEXT NOT NULL,
            arquivo_origem TEXT NOT NULL,
            modo TEXT NOT NULL,
            sheet_uuid BLOB,
            sheet_name TEXT,
            blocos_destino TEXT NOT NULL,
            novos INTEGER NOT NULL,
            atualizados INTEGER NOT NULL,
            excluidos INTEGER NOT NULL,
            ignorados INTEGER NOT NULL,
            erros INTEGER NOT NULL,
            perfil_usado TEXT,
            backup_arquivo TEXT
        );
        """
    )


def create_v7_indexes(conn: sqlite3.Connection) -> None:
    conn.executescript(
        """
        CREATE INDEX idx_sheets_position ON sheets(position);
        CREATE INDEX idx_record_types_sheet ON record_types(sheet_seq);
        CREATE INDEX idx_fields_type ON fields(type_seq, position);
        CREATE INDEX idx_cross_deps_source ON cross_sheet_deps(source_sheet_seq, source_field_seq);
        CREATE INDEX idx_records_sheet_parent ON records(sheet_seq, parent_seq, parent_field_seq, position);
        """
    )


def extract_view_column_widths(src: sqlite3.Connection) -> dict[bytes, float]:
    widths: dict[bytes, float] = {}
    if not table_exists(src, "saved_views"):
        return widths
    row = src.execute(
        "SELECT view_json FROM saved_views WHERE is_default = 1 OR name = 'default' ORDER BY is_default DESC LIMIT 1"
    ).fetchone()
    if not row or not row[0]:
        return widths
    try:
        parsed = json.loads(row[0])
    except json.JSONDecodeError:
        return widths
    raw_widths = parsed.get("column_widths")
    if isinstance(raw_widths, dict):
        for fid_str, w in raw_widths.items():
            try:
                f_uuid = uuid.UUID(str(fid_str)).bytes
                w_f = float(w)
                if w_f > 0:
                    widths[f_uuid] = w_f
            except (ValueError, TypeError):
                continue
    return widths


def strip_column_widths_from_view_json(raw_json: str) -> str:
    try:
        parsed = json.loads(raw_json)
    except json.JSONDecodeError:
        return raw_json
    if isinstance(parsed, dict) and "column_widths" in parsed:
        parsed.pop("column_widths", None)
        return json.dumps(parsed, ensure_ascii=False, separators=(",", ":"))
    return raw_json


def _count_table(conn: sqlite3.Connection, table: str, where: str = "") -> int:
    if not table_exists(conn, table):
        return 0
    sql = f"SELECT COUNT(*) FROM {table}"
    if where:
        sql += f" WHERE {where}"
    return int(conn.execute(sql).fetchone()[0])


def audit_conversion(src: sqlite3.Connection, dst: sqlite3.Connection) -> dict[str, Any]:
    """Audita integridade, FKs, contagens e conteúdos exatos entre v6 e v7."""
    integrity = dst.execute("PRAGMA integrity_check").fetchone()[0]
    if integrity != "ok":
        raise ConversionError(f"auditoria falhou: PRAGMA integrity_check = {integrity!r}")

    fk_rows = dst.execute("PRAGMA foreign_key_check").fetchall()
    if fk_rows:
        raise ConversionError(
            f"auditoria falhou: PRAGMA foreign_key_check retornou {len(fk_rows)} violação(ões): {fk_rows[:3]}"
        )

    counts_to_check: list[tuple[str, int, int]] = [
        ("record_types (blocos)", _count_table(src, "record_types"), _count_table(dst, "record_types")),
        ("fields (total)", _count_table(src, "fields"), _count_table(dst, "fields")),
        ("fields (escalares)", _count_table(src, "fields", "kind = 0"), _count_table(dst, "fields", "kind = 0")),
        ("fields (coleções)", _count_table(src, "fields", "kind = 1"), _count_table(dst, "fields", "kind = 1")),
        (
            "fields (com fórmula)",
            _count_table(src, "fields", "formula_canonical IS NOT NULL AND TRIM(formula_canonical) != ''"),
            _count_table(dst, "fields", "formula_canonical IS NOT NULL AND TRIM(formula_canonical) != ''"),
        ),
        ("fields (format_id != NULL)", _count_table(src, "fields", "format_id IS NOT NULL"), _count_table(dst, "fields", "format_id IS NOT NULL")),
        ("records (total)", _count_table(src, "records"), _count_table(dst, "records")),
        ("records (raízes)", _count_table(src, "records", "parent_seq IS NULL"), _count_table(dst, "records", "parent_seq IS NULL")),
        ("scalar_values (total)", _count_table(src, "scalar_values"), _count_table(dst, "scalar_values")),
        ("cell_overrides (total)", _count_table(src, "cell_overrides"), _count_table(dst, "cell_overrides")),
        ("cell_overrides (literais)", _count_table(src, "cell_overrides", "override_kind = 0"), _count_table(dst, "cell_overrides", "override_kind = 0")),
        ("cell_overrides (fórmulas)", _count_table(src, "cell_overrides", "override_kind = 1"), _count_table(dst, "cell_overrides", "override_kind = 1")),
        ("format_pool", _count_table(src, "format_pool"), _count_table(dst, "format_pool")),
        ("cell_formats", _count_table(src, "cell_formats"), _count_table(dst, "cell_formats")),
        ("custom_formats", _count_table(src, "custom_formats"), _count_table(dst, "custom_formats")),
        ("conditional_formats", _count_table(src, "conditional_formats"), _count_table(dst, "conditional_formats")),
        ("column_groups", _count_table(src, "column_groups"), _count_table(dst, "column_groups")),
        ("block_charts", _count_table(src, "block_charts"), _count_table(dst, "block_charts")),
        ("views (saved_views vs sheet_views)", _count_table(src, "saved_views"), _count_table(dst, "sheet_views")),
        ("perfis_importacao", _count_table(src, "perfis_importacao"), _count_table(dst, "perfis_importacao")),
        ("historico_importacoes", _count_table(src, "historico_importacoes"), _count_table(dst, "historico_importacoes")),
    ]

    for label, c_src, c_dst in counts_to_check:
        if c_src != c_dst:
            raise ConversionError(
                f"auditoria falhou em {label}: origem={c_src}, destino={c_dst}"
            )

    # Contagem de scalar_values por value_kind
    src_vk = dict(
        src.execute(
            "SELECT value_kind, COUNT(*) FROM scalar_values GROUP BY value_kind"
        ).fetchall()
    )
    dst_vk = dict(
        dst.execute(
            "SELECT value_kind, COUNT(*) FROM scalar_values GROUP BY value_kind"
        ).fetchall()
    )
    if src_vk != dst_vk:
        raise ConversionError(
            f"auditoria falhou em scalar_values por value_kind: origem={src_vk}, destino={dst_vk}"
        )

    # Conferência exata de conteúdo: fórmulas de colunas
    src_formulas = set(
        src.execute(
            "SELECT uuid, formula_canonical FROM fields WHERE formula_canonical IS NOT NULL AND TRIM(formula_canonical) != ''"
        ).fetchall()
    )
    dst_formulas = set(
        dst.execute(
            "SELECT uuid, formula_canonical FROM fields WHERE formula_canonical IS NOT NULL AND TRIM(formula_canonical) != ''"
        ).fetchall()
    )
    if src_formulas != dst_formulas:
        raise ConversionError("auditoria falhou: divergência no conjunto de fórmulas de colunas")

    # Conferência exata de conteúdo: exceções de célula (literais e fórmulas)
    if table_exists(src, "cell_overrides"):
        ovr_sql = """
            SELECT r.uuid, f.uuid, o.override_kind, o.value_kind, o.int_val, o.blob_val, o.text_val, o.invalid_target
            FROM cell_overrides o
            JOIN records r ON r.seq = o.rec_seq
            JOIN fields f ON f.seq = o.field_seq
        """
        if set(src.execute(ovr_sql).fetchall()) != set(dst.execute(ovr_sql).fetchall()):
            raise ConversionError("auditoria falhou: divergência no conteúdo de cell_overrides")

    # Conferência exata de conteúdo: format_pool, formatos de coluna e formatos de célula
    src_pool = set(src.execute("SELECT format_json FROM format_pool").fetchall())
    dst_pool = set(dst.execute("SELECT format_json FROM format_pool").fetchall())
    if src_pool != dst_pool:
        raise ConversionError("auditoria falhou: divergência em format_pool")

    fld_fmt_sql = """
        SELECT f.uuid, fp.format_json
        FROM fields f
        JOIN format_pool fp ON fp.id = f.format_id
    """
    if set(src.execute(fld_fmt_sql).fetchall()) != set(dst.execute(fld_fmt_sql).fetchall()):
        raise ConversionError("auditoria falhou: divergência nos formatos de colunas")

    cell_fmt_sql = """
        SELECT r.uuid, f.uuid, fp.format_json
        FROM cell_formats cf
        JOIN records r ON r.seq = cf.rec_seq
        JOIN fields f ON f.seq = cf.field_seq
        JOIN format_pool fp ON fp.id = cf.format_id
    """
    if set(src.execute(cell_fmt_sql).fetchall()) != set(dst.execute(cell_fmt_sql).fetchall()):
        raise ConversionError("auditoria falhou: divergência em cell_formats")

    # Conferência exata de conteúdo: conditional_formats e custom_formats
    if table_exists(src, "conditional_formats"):
        cf_sql = """
            SELECT c.id, f.uuid, c.priority, c.enabled, c.stop_if_true, c.scope, c.respect_filter, c.rule_json
            FROM conditional_formats c
            JOIN fields f ON f.seq = c.field_seq
        """
        if set(src.execute(cf_sql).fetchall()) != set(dst.execute(cf_sql).fetchall()):
            raise ConversionError("auditoria falhou: divergência em conditional_formats")

    if table_exists(src, "custom_formats"):
        cust_sql = "SELECT uuid, name, canonical FROM custom_formats"
        if set(src.execute(cust_sql).fetchall()) != set(dst.execute(cust_sql).fetchall()):
            raise ConversionError("auditoria falhou: divergência em custom_formats")

    # Garante ausência de `column_widths` duplicada em `sheet_views.view_json`
    for (vjson,) in dst.execute("SELECT view_json FROM sheet_views").fetchall():
        try:
            parsed = json.loads(vjson)
        except json.JSONDecodeError as exc:
            raise ConversionError(f"sheet_views.view_json inválido: {exc}") from exc
        if isinstance(parsed, dict) and "column_widths" in parsed:
            raise ConversionError("auditoria falhou: sheet_views.view_json ainda contém column_widths")

    return {
        "blocks": _count_table(dst, "record_types"),
        "fields": _count_table(dst, "fields"),
        "formula_fields": _count_table(
            dst, "fields", "formula_canonical IS NOT NULL AND TRIM(formula_canonical) != ''"
        ),
        "records": _count_table(dst, "records"),
        "root_records": _count_table(dst, "records", "parent_seq IS NULL"),
        "scalar_values": _count_table(dst, "scalar_values"),
        "cell_overrides": _count_table(dst, "cell_overrides"),
        "format_pool": _count_table(dst, "format_pool"),
        "cell_formats": _count_table(dst, "cell_formats"),
        "custom_formats": _count_table(dst, "custom_formats"),
        "conditional_formats": _count_table(dst, "conditional_formats"),
        "column_groups": _count_table(dst, "column_groups"),
        "block_charts": _count_table(dst, "block_charts"),
        "sheet_views": _count_table(dst, "sheet_views"),
        "import_profiles": _count_table(dst, "perfis_importacao"),
        "import_history": _count_table(dst, "historico_importacoes"),
    }


def convert_v6_to_v7(
    src_path: Path,
    dst_path: Path,
    sheet_name_override: str | None = None,
    force: bool = False,
) -> dict[str, Any]:
    if not src_path.exists():
        raise ConversionError(f"arquivo de origem não encontrado: {src_path}")
    if not src_path.is_file():
        raise ConversionError(f"origem não é um arquivo regular: {src_path}")

    dst_parent = dst_path.parent if str(dst_path.parent) else Path(".")
    if not dst_parent.exists():
        raise ConversionError(f"diretório de destino não existe: {dst_parent}")

    if src_path.resolve() == dst_path.resolve():
        raise ConversionError(
            "origem e destino não podem ser o mesmo arquivo; informe um caminho novo para preservar o original"
        )
    if dst_path.exists() and not force:
        raise ConversionError(
            f"arquivo de destino já existe: {dst_path} (use --force para sobrescrever)"
        )

    try:
        src = open_readonly_sqlite(src_path)
    except sqlite3.Error as exc:
        raise ConversionError(f"falha ao abrir origem como SQLite: {exc}") from exc

    tmp_path: Path | None = None
    dst: sqlite3.Connection | None = None
    try:
        app_id = src.execute("PRAGMA application_id").fetchone()[0]
        if app_id != SQLITE_APP_ID:
            raise ConversionError(
                f"arquivo inválido: application_id=0x{app_id:08X} (esperado 0x{SQLITE_APP_ID:08X})"
            )

        if not table_exists(src, "document_meta"):
            raise ConversionError("arquivo inválido: tabela document_meta ausente")

        meta_cols = {
            row[1] for row in src.execute("PRAGMA table_info(document_meta)").fetchall()
        }
        ver_row = src.execute(
            "SELECT format_version FROM document_meta WHERE id = 1"
        ).fetchone()
        if not ver_row:
            raise ConversionError("arquivo inválido: linha id=1 ausente em document_meta")
        fmt_ver = int(ver_row[0])
        if fmt_ver != REQUIRED_SOURCE_VERSION:
            raise ConversionError(
                f"versão não suportada pelo conversor: encontrado .eda v{fmt_ver}; "
                f"este script converte somente .eda v{REQUIRED_SOURCE_VERSION} para v{TARGET_VERSION}"
            )

        required_v6_cols = {
            "document_id",
            "revision",
            "mode",
            "title",
            "root_type_seq",
            "created_at_ms",
            "updated_at_ms",
        }
        if not required_v6_cols.issubset(meta_cols):
            raise ConversionError("document_meta v6 incompleta ou corrompida")

        (
            document_id,
            revision,
            mode,
            title,
            root_type_seq,
            created_at_ms,
            _updated_at_ms,
        ) = src.execute(
            """
            SELECT document_id, revision, mode, title, root_type_seq, created_at_ms, updated_at_ms
            FROM document_meta WHERE id = 1
            """
        ).fetchone()

        if sheet_name_override is not None:
            sheet_name = validate_sheet_name(sheet_name_override)
        else:
            root_row = src.execute(
                "SELECT name FROM record_types WHERE seq = ?",
                (root_type_seq,),
            ).fetchone()
            sheet_name = sanitize_default_sheet_name(root_row[0] if root_row else None)

        view_widths = extract_view_column_widths(src)
        now_ms = int(time.time() * 1000)
        sheet_uuid = uuid.uuid4().bytes
        record_count = _count_table(src, "records")

        fd, tmp_str = tempfile.mkstemp(
            prefix=f".{dst_path.name}.",
            suffix=".tmp",
            dir=str(dst_parent),
        )
        os.close(fd)
        tmp_path = Path(tmp_str)

        dst = sqlite3.connect(str(tmp_path))
        create_v7_schema(dst)

        with dst:
            dst.execute(
                """
                INSERT INTO document_meta (
                    id, document_id, format_version, min_reader_version, min_writer_version,
                    revision, mode, title, active_sheet_seq, created_at_ms, updated_at_ms
                ) VALUES (1, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)
                """,
                (
                    document_id,
                    TARGET_VERSION,
                    TARGET_VERSION,
                    TARGET_VERSION,
                    revision,
                    mode,
                    title,
                    created_at_ms,
                    now_ms,
                ),
            )

            if table_exists(src, "document_capabilities"):
                caps = src.execute(
                    "SELECT name, min_version, required_for_read, required_for_write FROM document_capabilities"
                ).fetchall()
                dst.executemany(
                    "INSERT INTO document_capabilities (name, min_version, required_for_read, required_for_write) VALUES (?, ?, ?, ?)",
                    [(n, max(int(mv), TARGET_VERSION), rr, rw) for (n, mv, rr, rw) in caps],
                )

            if table_exists(src, "format_pool"):
                dst.executemany(
                    "INSERT INTO format_pool (id, format_json) VALUES (?, ?)",
                    src.execute("SELECT id, format_json FROM format_pool"),
                )

            if table_exists(src, "custom_formats"):
                dst.executemany(
                    "INSERT INTO custom_formats (seq, uuid, name, canonical) VALUES (?, ?, ?, ?)",
                    src.execute("SELECT seq, uuid, name, canonical FROM custom_formats"),
                )

            dst.execute(
                """
                INSERT INTO sheets (
                    seq, uuid, name, position, sheet_kind, kind_config_json,
                    color_rgba, icon_key, root_type_seq, record_count, data_revision,
                    created_at_ms, updated_at_ms
                ) VALUES (1, ?, ?, 0, 'data', NULL, NULL, NULL, ?, ?, 1, ?, ?)
                """,
                (sheet_uuid, sheet_name, root_type_seq, record_count, created_at_ms, now_ms),
            )

            dst.executemany(
                "INSERT INTO record_types (seq, sheet_seq, uuid, name) VALUES (?, 1, ?, ?)",
                src.execute("SELECT seq, uuid, name FROM record_types"),
            )

            field_rows = []
            for row in src.execute(
                """
                SELECT seq, uuid, type_seq, position, name, kind, scalar_kind, item_type_seq,
                       format_id, width, list_options_json, formula_canonical, unique_policy, unique_scope
                FROM fields
                """
            ):
                f_uuid = row[1]
                width = row[9]
                if width is None and f_uuid in view_widths:
                    width = view_widths[f_uuid]
                field_rows.append(
                    (
                        row[0],
                        f_uuid,
                        row[2],
                        row[3],
                        row[4],
                        row[5],
                        row[6],
                        row[7],
                        row[8],
                        width,
                        row[10],
                        row[11],
                        row[12],
                        row[13],
                    )
                )
            dst.executemany(
                """
                INSERT INTO fields (
                    seq, uuid, type_seq, position, name, kind, scalar_kind, item_type_seq,
                    format_id, width, list_options_json, formula_canonical, unique_policy, unique_scope
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                """,
                field_rows,
            )

            if table_exists(src, "column_groups"):
                dst.executemany(
                    "INSERT INTO column_groups (seq, uuid, type_seq, fields_seq_json, summary_on_left) VALUES (?, ?, ?, ?, ?)",
                    src.execute(
                        "SELECT seq, uuid, type_seq, fields_seq_json, summary_on_left FROM column_groups"
                    ),
                )

            if table_exists(src, "conditional_formats"):
                dst.executemany(
                    """
                    INSERT INTO conditional_formats (
                        id, field_seq, priority, enabled, stop_if_true, scope, respect_filter, rule_json
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    src.execute(
                        "SELECT id, field_seq, priority, enabled, stop_if_true, scope, respect_filter, rule_json FROM conditional_formats"
                    ),
                )

            if table_exists(src, "block_charts"):
                dst.executemany(
                    """
                    INSERT INTO block_charts (id, type_seq, position, title, enabled, width_px, kind_json)
                    VALUES (?, ?, ?, ?, ?, ?, ?)
                    """,
                    src.execute(
                        "SELECT id, type_seq, position, title, enabled, width_px, kind_json FROM block_charts"
                    ),
                )

            dst.executemany(
                """
                INSERT INTO records (seq, sheet_seq, uuid, type_seq, parent_seq, parent_field_seq, position, updated_rev)
                VALUES (?, 1, ?, ?, ?, ?, ?, ?)
                """,
                src.execute(
                    "SELECT seq, uuid, type_seq, parent_seq, parent_field_seq, position, updated_rev FROM records"
                ),
            )

            dst.executemany(
                """
                INSERT INTO scalar_values (sheet_seq, rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target)
                VALUES (1, ?, ?, ?, ?, ?, ?, ?)
                """,
                src.execute(
                    "SELECT rec_seq, field_seq, value_kind, int_val, blob_val, text_val, invalid_target FROM scalar_values"
                ),
            )

            if table_exists(src, "cell_formats"):
                dst.executemany(
                    "INSERT INTO cell_formats (sheet_seq, rec_seq, field_seq, format_id) VALUES (1, ?, ?, ?)",
                    src.execute("SELECT rec_seq, field_seq, format_id FROM cell_formats"),
                )

            if table_exists(src, "cell_overrides"):
                dst.executemany(
                    """
                    INSERT INTO cell_overrides (sheet_seq, rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target)
                    VALUES (1, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    src.execute(
                        "SELECT rec_seq, field_seq, override_kind, value_kind, int_val, blob_val, text_val, invalid_target FROM cell_overrides"
                    ),
                )

            if table_exists(src, "saved_views"):
                view_rows = []
                for vid, name, pos, is_def, vjson, upd in src.execute(
                    "SELECT id, name, position, is_default, view_json, updated_at_ms FROM saved_views"
                ):
                    cleaned_json = strip_column_widths_from_view_json(vjson)
                    view_rows.append((vid, 1, name, pos, is_def, cleaned_json, upd))
                dst.executemany(
                    """
                    INSERT INTO sheet_views (id, sheet_seq, name, position, is_default, view_json, updated_at_ms)
                    VALUES (?, ?, ?, ?, ?, ?, ?)
                    """,
                    view_rows,
                )

            if table_exists(src, "perfis_importacao"):
                dst.executemany(
                    """
                    INSERT INTO perfis_importacao (id, nome, tipo, sheet_uuid, bloco_destino, criado_em, atualizado_em, versao_formato, config)
                    VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (r[0], r[1], r[2], sheet_uuid, r[3], r[4], r[5], r[6], r[7])
                        for r in src.execute(
                            "SELECT id, nome, tipo, bloco_destino, criado_em, atualizado_em, versao_formato, config FROM perfis_importacao"
                        )
                    ],
                )

            if table_exists(src, "historico_importacoes"):
                dst.executemany(
                    """
                    INSERT INTO historico_importacoes (
                        id, ocorrido_em, arquivo_origem, modo, sheet_uuid, sheet_name,
                        blocos_destino, novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    [
                        (
                            r[0],
                            r[1],
                            r[2],
                            r[3],
                            sheet_uuid,
                            sheet_name,
                            r[4],
                            r[5],
                            r[6],
                            r[7],
                            r[8],
                            r[9],
                            r[10],
                            r[11],
                        )
                        for r in src.execute(
                            """
                            SELECT id, ocorrido_em, arquivo_origem, modo, blocos_destino,
                                   novos, atualizados, excluidos, ignorados, erros, perfil_usado, backup_arquivo
                            FROM historico_importacoes
                            """
                        )
                    ],
                )

            create_v7_indexes(dst)

        summary = audit_conversion(src, dst)
        summary["sheet_name"] = sheet_name
        summary["source"] = str(src_path)
        summary["destination"] = str(dst_path)

        dst.close()
        dst = None

        # fsync antes do rename atômico ("r+b" é necessário no Windows para FlushFileBuffers)
        with open(tmp_path, "r+b") as f_sync:
            os.fsync(f_sync.fileno())
        os.replace(tmp_path, dst_path)
        tmp_path = None
        return summary
    except sqlite3.Error as exc:
        raise ConversionError(f"erro SQLite durante conversão: {exc}") from exc
    finally:
        if dst is not None:
            dst.close()
        src.close()
        if tmp_path is not None and tmp_path.exists():
            try:
                tmp_path.unlink()
            except OSError:
                pass


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Converte arquivo Nestor .eda v6 para o formato multi-abas .eda v7."
    )
    parser.add_argument("source", type=Path, help="Caminho do arquivo .eda v6 de origem (somente leitura)")
    parser.add_argument("destination", type=Path, help="Caminho do novo arquivo .eda v7 de destino")
    parser.add_argument(
        "--sheet-name",
        dest="sheet_name",
        default=None,
        help="Nome opcional para a aba inicial (padrão: nome do bloco raiz ou 'Planilha 1')",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help="Permite sobrescrever o arquivo de destino caso já exista",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)
    try:
        summary = convert_v6_to_v7(
            args.source,
            args.destination,
            sheet_name_override=args.sheet_name,
            force=args.force,
        )
    except ConversionError as exc:
        print(f"Erro: {exc}", file=sys.stderr)
        return 1

    print(
        f"Conversão v6 -> v7 concluída com auditoria OK: {summary['destination']}\n"
        f"  Aba inicial: {summary['sheet_name']}\n"
        f"  Blocos: {summary['blocks']} | Colunas: {summary['fields']} (fórmulas: {summary['formula_fields']})\n"
        f"  Registros: {summary['records']} (raízes: {summary['root_records']}) | Valores escalares: {summary['scalar_values']}\n"
        f"  Exceções: {summary['cell_overrides']} | Formatos (pool/célula/custom/cond): "
        f"{summary['format_pool']}/{summary['cell_formats']}/{summary['custom_formats']}/{summary['conditional_formats']}\n"
        f"  Grupos: {summary['column_groups']} | Gráficos: {summary['block_charts']} | "
        f"Visões: {summary['sheet_views']} | Perfis: {summary['import_profiles']} | Histórico: {summary['import_history']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
