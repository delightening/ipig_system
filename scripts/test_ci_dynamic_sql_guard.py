"""ci_dynamic_sql_guard 的回歸測試：python3 scripts/test_ci_dynamic_sql_guard.py"""
import unittest

from ci_dynamic_sql_guard import ALIAS_RE, find_sites


class FindSites(unittest.TestCase):
    def test_multiline_format_is_caught(self):
        # 舊的逐行 grep 漏掉的正是這個形狀
        src = 'sqlx::query(sqlx::AssertSqlSafe(format!(\n    "SELECT * FROM {t}"\n)))'
        self.assertEqual(find_sites(src), [1])

    def test_reason_exempts(self):
        src = "// SQL-SAFE: table 來自常數陣列\nsqlx::query(AssertSqlSafe(sql))"
        self.assertEqual(find_sites(src), [])

    def test_empty_reason_does_not_exempt(self):
        self.assertEqual(find_sites("// SQL-SAFE:\nsqlx::query(AssertSqlSafe(sql))"), [2])

    def test_reason_too_far_does_not_exempt(self):
        src = "// SQL-SAFE: x\n" + "\n" * 5 + "query(AssertSqlSafe(sql))"
        self.assertEqual(find_sites(src), [7])

    def test_comment_mention_is_ignored(self):
        self.assertEqual(find_sites("// 用 AssertSqlSafe(sql) 包起來"), [])

    def test_builder_push_non_literal(self):
        src = (
            'let mut qb = QueryBuilder::new("SELECT 1");\n'
            'qb.push(" AND a = ");\nqb.push_bind(x);\nqb.push(format!("{x}"));\nqb.push(x);'
        )
        self.assertEqual(find_sites(src), [4, 5])

    def test_builder_param_and_new(self):
        src = "fn f(b: &mut QueryBuilder<'_, Postgres>) { b.push(x); }\nQueryBuilder::new(sql)"
        self.assertEqual(find_sites(src), [1, 2])

    def test_vec_push_is_ignored(self):
        self.assertEqual(find_sites('let mut v = Vec::new();\nv.push(format!("{x}"));'), [])

    def test_alias(self):
        self.assertTrue(ALIAS_RE.search("use sqlx::AssertSqlSafe as Raw;"))


if __name__ == "__main__":
    unittest.main()
