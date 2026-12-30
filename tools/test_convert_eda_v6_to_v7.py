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

"""Testes automatizados para tools/convert_eda_v6_to_v7.py (T06)."""

from __future__ import annotations

import hashlib
import json
import sqlite3
import tempfile
import unittest
import uuid
from pathlib import Path

import convert_eda_v6_to_v7 as conv


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def build_rich_v6_fixture(path: Path, root_block_name: str = "Pedidos") -> dict[str, bytes]:
    """Cria um arquivo .eda v6 completo (3 níveis, fórmulas, overrides, Value::Invalid,
    formatos, condicionais, Gantt, grupos de colunas, visões, perfis e histórico)."""
    ids = {
        "doc_id": uuid.uuid4().bytes,
        "t_root": uuid.uuid4().bytes,
        "t_item": uuid.uuid4().bytes,
        "t_lote": uuid.uuid4().bytes,
        "f_cli": uuid.uuid4().bytes,
        "f_itens": uuid.uuid4().bytes,
        "f_prod": uuid.uuid4().bytes,
        "f_qtde": uuid.uuid4().bytes,
        "f_unit": uuid.uuid4().bytes,
        "f_total": uuid.uuid4().bytes,
        "f_lotes": uuid.uuid4().bytes,
        "f_cod": uuid.uuid4().bytes,
        "r_ped1": uuid.uuid4().bytes,
        "r_item1": uuid.uuid4().bytes,
        "r_item2": uuid.uuid4().bytes,
        "r_lote1": uuid.uuid4().bytes,
    }
    conn = sqlite3.connect(str(path))
    conn.executescript(
        f"""
        PRAGMA application_id = {conv.SQLITE_APP_ID};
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
            root_type_seq INTEGER NOT NULL,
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
        CREATE TABLE record_types (
            seq INTEGER PRIMARY KEY,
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
        CREATE TABLE custom_formats (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            name TEXT NOT NULL,
            canonical TEXT NOT NULL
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
        CREATE TABLE records (
            seq INTEGER PRIMARY KEY,
            uuid BLOB NOT NULL UNIQUE,
            type_seq INTEGER NOT NULL REFERENCES record_types(seq),
            parent_seq INTEGER REFERENCES records(seq) ON DELETE CASCADE,
            parent_field_seq INTEGER REFERENCES fields(seq),
            position INTEGER NOT NULL,
            updated_rev INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE scalar_values (
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            value_kind INTEGER NOT NULL,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE cell_formats (
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            format_id INTEGER NOT NULL REFERENCES format_pool(id),
            PRIMARY KEY (rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE cell_overrides (
            rec_seq INTEGER NOT NULL REFERENCES records(seq) ON DELETE CASCADE,
            field_seq INTEGER NOT NULL REFERENCES fields(seq) ON DELETE CASCADE,
            override_kind INTEGER NOT NULL,
            value_kind INTEGER,
            int_val INTEGER,
            blob_val BLOB,
            text_val TEXT,
            invalid_target INTEGER,
            PRIMARY KEY (rec_seq, field_seq)
        ) WITHOUT ROWID;
        CREATE TABLE saved_views (
            id BLOB PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            position INTEGER NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            view_json TEXT NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE perfis_importacao (
            id TEXT PRIMARY KEY,
            nome TEXT NOT NULL,
            tipo TEXT NOT NULL,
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

    f_qtde_str = str(uuid.UUID(bytes=ids["f_qtde"]))
    f_unit_str = str(uuid.UUID(bytes=ids["f_unit"]))
    f_cli_str = str(uuid.UUID(bytes=ids["f_cli"]))
    formula_total = f"=@F({f_qtde_str})*@F({f_unit_str})"

    with conn:
        conn.execute(
            "INSERT INTO document_meta VALUES (1, ?, 6, 6, 6, 3, 'local', 'Fixture V6', 1, 1700000000000, 1700000005000)",
            (ids["doc_id"],),
        )
        conn.execute(
            "INSERT INTO document_capabilities VALUES ('conditional_formats', 6, 0, 1)"
        )
        conn.execute(
            "INSERT INTO document_capabilities VALUES ('block_charts', 6, 0, 1)"
        )
        conn.execute("INSERT INTO format_pool VALUES (1, '{\"bold\":true}')")
        conn.execute("INSERT INTO format_pool VALUES (2, '{\"italic\":true}')")
        conn.execute(
            "INSERT INTO custom_formats VALUES (1, ?, 'RealBRL', '\"R$\" #,##0.00')",
            (uuid.uuid4().bytes,),
        )
        conn.executemany(
            "INSERT INTO record_types VALUES (?, ?, ?)",
            [
                (1, ids["t_root"], root_block_name),
                (2, ids["t_item"], "Itens"),
                (3, ids["t_lote"], "Lotes"),
            ],
        )
        conn.executemany(
            "INSERT INTO fields VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            [
                (1, ids["f_cli"], 1, 0, "Cliente", 0, 0, None, 1, None, None, None, "enforce", "block"),
                (2, ids["f_itens"], 1, 1, "Itens", 1, None, 2, None, None, None, None, "none", "block"),
                (3, ids["f_prod"], 2, 0, "Produto", 0, 0, None, None, 180.0, None, None, "none", "block"),
                (4, ids["f_qtde"], 2, 1, "Qtde", 0, 1, None, None, 90.0, None, None, "none", "block"),
                (5, ids["f_unit"], 2, 2, "Unit", 0, 1, None, 2, 100.0, None, None, "none", "block"),
                (6, ids["f_total"], 2, 3, "Total", 0, 1, None, 1, 110.0, None, formula_total, "none", "block"),
                (7, ids["f_lotes"], 2, 4, "Lotes", 1, None, 3, None, None, None, None, "none", "block"),
                (8, ids["f_cod"], 3, 0, "Lote", 0, 0, None, None, 120.0, None, None, "none", "block"),
            ],
        )
        conn.execute(
            "INSERT INTO column_groups VALUES (1, ?, 2, '[3,4]', 1)",
            (uuid.uuid4().bytes,),
        )
        conn.execute(
            "INSERT INTO conditional_formats VALUES (?, 5, 0, 1, 0, 'block', 1, '{\"highlight\":{\"condition\":{\"greater_than\":\"10\"},\"style\":{\"bold\":true}}}')",
            (uuid.uuid4().bytes,),
        )
        conn.execute(
            "INSERT INTO block_charts VALUES (?, 2, 0, 'Gantt', 1, 220, '{\"gantt\":{\"start_field\":\""
            + f_qtde_str
            + "\",\"end_field\":\""
            + f_unit_str
            + "\"}}')",
            (uuid.uuid4().bytes,),
        )
        conn.executemany(
            "INSERT INTO records VALUES (?, ?, ?, ?, ?, ?, 1)",
            [
                (1, ids["r_ped1"], 1, None, None, 0),
                (2, ids["r_item1"], 2, 1, 2, 0),
                (3, ids["r_item2"], 2, 1, 2, 1),
                (4, ids["r_lote1"], 3, 2, 7, 0),
            ],
        )
        conn.executemany(
            "INSERT INTO scalar_values VALUES (?, ?, ?, ?, ?, ?, ?)",
            [
                (1, 1, 1, None, None, "ACME Ltda", None),
                (2, 3, 1, None, None, "Teclado", None),
                (2, 4, 2, 5, None, None, None),
                (2, 5, 2, 120, None, None, None),
                (3, 3, 1, None, None, "Mouse", None),
                (3, 4, 8, None, None, "abc-invalido", 1),
                (4, 8, 1, None, None, "L-001", None),
            ],
        )
        conn.execute("INSERT INTO cell_formats VALUES (1, 1, 2)")
        conn.execute("INSERT INTO cell_overrides VALUES (2, 6, 0, 2, 999, NULL, NULL, NULL)")
        conn.execute(
            "INSERT INTO cell_overrides VALUES (3, 6, 1, NULL, NULL, NULL, ?, NULL)",
            (f"=@F({f_qtde_str})*10",),
        )
        view_obj = {
            "collapsed_blocks": [],
            "filters": {},
            "sorts": {},
            "aggregations": {},
            "column_widths": {f_cli_str: 235.0},
            "include_filtered_in_totals": False,
        }
        conn.execute(
            "INSERT INTO saved_views VALUES (?, 'default', 0, 1, ?, 1700000005000)",
            (uuid.uuid4().bytes, json.dumps(view_obj)),
        )
        conn.execute(
            "INSERT INTO perfis_importacao VALUES ('p1', 'Perfil 1', 'importacao', 'Pedidos', 'unix:1', 'unix:1', 1, '{}')"
        )
        conn.execute(
            "INSERT INTO historico_importacoes VALUES ('h1', 'unix:2', 'vendas.xlsx', 'mesclar', '[\"Pedidos\"]', 5, 1, 0, 0, 0, 'Perfil 1', NULL)"
        )
    conn.close()
    return ids


class TestConvertEdaV6ToV7(unittest.TestCase):
    def test_rich_v6_converts_cleanly_preserves_original_and_migrates_widths(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp) / "pasta com espaços e áéç"
            base.mkdir()
            src = base / "origem v6.eda"
            dst = base / "destino v7.eda"
            ids = build_rich_v6_fixture(src, root_block_name="Pedidos 2026")
            hash_before = sha256_file(src)

            summary = conv.convert_v6_to_v7(src, dst)
            self.assertEqual(sha256_file(src), hash_before, "origem nunca pode ser alterada")
            self.assertEqual(summary["sheet_name"], "Pedidos 2026")
            self.assertEqual(summary["blocks"], 3)
            self.assertEqual(summary["fields"], 8)
            self.assertEqual(summary["formula_fields"], 1)
            self.assertEqual(summary["records"], 4)
            self.assertEqual(summary["root_records"], 1)
            self.assertEqual(summary["scalar_values"], 7)
            self.assertEqual(summary["cell_overrides"], 2)
            self.assertEqual(summary["cell_formats"], 1)
            self.assertEqual(summary["conditional_formats"], 1)
            self.assertEqual(summary["custom_formats"], 1)
            self.assertEqual(summary["block_charts"], 1)

            conn = sqlite3.connect(str(dst))
            try:
                ver, active_seq = conn.execute(
                    "SELECT format_version, active_sheet_seq FROM document_meta WHERE id = 1"
                ).fetchone()
                self.assertEqual(ver, 7)
                self.assertEqual(active_seq, 1)

                # Largura da coluna Cliente (que estava apenas em saved_views.column_widths) foi migrada para fields.width
                cli_width = conn.execute(
                    "SELECT width FROM fields WHERE uuid = ?", (ids["f_cli"],)
                ).fetchone()[0]
                self.assertAlmostEqual(cli_width, 235.0)

                # sheet_views.view_json não contém mais column_widths
                vjson = conn.execute("SELECT view_json FROM sheet_views").fetchone()[0]
                self.assertNotIn("column_widths", json.loads(vjson))
            finally:
                conn.close()

    def test_refuses_non_v6_in_place_and_overwrite_without_force(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            v5 = base / "v5.eda"
            c = sqlite3.connect(str(v5))
            c.executescript(
                f"PRAGMA application_id = {conv.SQLITE_APP_ID};"
                "CREATE TABLE document_meta (id INTEGER PRIMARY KEY, format_version INTEGER);"
                "INSERT INTO document_meta VALUES (1, 5);"
            )
            c.close()
            h5 = sha256_file(v5)
            with self.assertRaises(conv.ConversionError):
                conv.convert_v6_to_v7(v5, base / "out.eda")
            self.assertEqual(sha256_file(v5), h5)
            self.assertFalse((base / "out.eda").exists())

            src = base / "src.eda"
            dst = base / "dst.eda"
            build_rich_v6_fixture(src, root_block_name="   ")
            with self.assertRaises(conv.ConversionError):
                conv.convert_v6_to_v7(src, src)

            summary = conv.convert_v6_to_v7(src, dst)
            self.assertEqual(summary["sheet_name"], "Planilha 1")

            with self.assertRaises(conv.ConversionError):
                conv.convert_v6_to_v7(src, dst, force=False)

            summary2 = conv.convert_v6_to_v7(src, dst, sheet_name_override="Vendas", force=True)
            self.assertEqual(summary2["sheet_name"], "Vendas")

    def test_audit_detects_divergence_and_aborts(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            src = base / "src.eda"
            dst = base / "dst.eda"
            build_rich_v6_fixture(src)
            conv.convert_v6_to_v7(src, dst)

            # Adultera uma fórmula no destino e verifica que audit_conversion falha
            c_src = conv.open_readonly_sqlite(src)
            c_dst = sqlite3.connect(str(dst))
            try:
                c_dst.execute("UPDATE fields SET formula_canonical = '=1+1' WHERE seq = 6")
                c_dst.commit()
                with self.assertRaises(conv.ConversionError):
                    conv.audit_conversion(c_src, c_dst)
            finally:
                c_src.close()
                c_dst.close()


if __name__ == "__main__":
    unittest.main()
