#include "tree_sitter/parser.h"

#ifdef KIBAN_CTOR_MARKER
#include <stdio.h>
__attribute__((constructor))
static void kiban_test_ctor(void) {
  FILE *f = fopen(KIBAN_CTOR_MARKER, "w");
  if (f) {
    fputs("loaded\n", f);
    fclose(f);
  }
}
#endif

#ifndef KIBAN_ABI_VERSION
#define KIBAN_ABI_VERSION 15
#endif

#define LANGUAGE_VERSION KIBAN_ABI_VERSION
#define STATE_COUNT 12
#define LARGE_STATE_COUNT 12
#define SYMBOL_COUNT 11
#define ALIAS_COUNT 0
#define TOKEN_COUNT 7
#define EXTERNAL_TOKEN_COUNT 0
#define FIELD_COUNT 0
#define MAX_ALIAS_SEQUENCE_LENGTH 0
#define PRODUCTION_ID_COUNT 1

enum ts_symbol_identifiers {
  sym_identifier = 1,
  sym_star = 2,
  sym_number = 3,
  anon_sym_COMMA = 4,
  anon_sym_SEMI = 5,
  sym_comment = 6,
  sym_program = 7,
  sym_statement = 8,
  aux_sym_program_repeat1 = 9,
  aux_sym_statement_repeat1 = 10,
};

static const char * const ts_symbol_names[] = {
  [ts_builtin_sym_end] = "end",
  [sym_identifier] = "identifier",
  [sym_star] = "star",
  [sym_number] = "number",
  [anon_sym_COMMA] = ",",
  [anon_sym_SEMI] = ";",
  [sym_comment] = "comment",
  [sym_program] = "program",
  [sym_statement] = "statement",
  [aux_sym_program_repeat1] = "program_repeat1",
  [aux_sym_statement_repeat1] = "statement_repeat1",
};

static const TSSymbol ts_symbol_map[] = {
  [ts_builtin_sym_end] = ts_builtin_sym_end,
  [sym_identifier] = sym_identifier,
  [sym_star] = sym_star,
  [sym_number] = sym_number,
  [anon_sym_COMMA] = anon_sym_COMMA,
  [anon_sym_SEMI] = anon_sym_SEMI,
  [sym_comment] = sym_comment,
  [sym_program] = sym_program,
  [sym_statement] = sym_statement,
  [aux_sym_program_repeat1] = aux_sym_program_repeat1,
  [aux_sym_statement_repeat1] = aux_sym_statement_repeat1,
};

static const TSSymbolMetadata ts_symbol_metadata[] = {
  [ts_builtin_sym_end] = { .visible = false, .named = true },
  [sym_identifier] = { .visible = true, .named = true },
  [sym_star] = { .visible = true, .named = true },
  [sym_number] = { .visible = true, .named = true },
  [anon_sym_COMMA] = { .visible = true, .named = false },
  [anon_sym_SEMI] = { .visible = true, .named = false },
  [sym_comment] = { .visible = true, .named = true },
  [sym_program] = { .visible = true, .named = true },
  [sym_statement] = { .visible = true, .named = true },
  [aux_sym_program_repeat1] = { .visible = false, .named = false },
  [aux_sym_statement_repeat1] = { .visible = false, .named = false },
};

static const TSSymbol ts_alias_sequences[PRODUCTION_ID_COUNT][1] = { {0} };
static const uint16_t ts_non_terminal_alias_map[] = { 0 };
static const TSStateId ts_primary_state_ids[STATE_COUNT] = {
  0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11
};

static bool ts_lex(TSLexer *lexer, TSStateId state) {
  START_LEXER();
  eof = lexer->eof(lexer);
  switch (state) {
    case 0:
      if (eof) ADVANCE(1);
      if (lookahead == ' ' || lookahead == '\t' || lookahead == '\r' || lookahead == '\n') SKIP(0);
      if (lookahead == '*') ADVANCE(2);
      if (lookahead == ',') ADVANCE(3);
      if (lookahead == ';') ADVANCE(4);
      if (lookahead == '-') ADVANCE(5);
      if (lookahead >= '0' && lookahead <= '9') ADVANCE(7);
      if ((lookahead >= 'A' && lookahead <= 'Z') || (lookahead >= 'a' && lookahead <= 'z') || lookahead == '_') ADVANCE(8);
      END_STATE();
    case 1:
      ACCEPT_TOKEN(ts_builtin_sym_end);
      END_STATE();
    case 2:
      ACCEPT_TOKEN(sym_star);
      END_STATE();
    case 3:
      ACCEPT_TOKEN(anon_sym_COMMA);
      END_STATE();
    case 4:
      ACCEPT_TOKEN(anon_sym_SEMI);
      END_STATE();
    case 5:
      if (lookahead == '-') ADVANCE(6);
      END_STATE();
    case 6:
      ACCEPT_TOKEN(sym_comment);
      if (lookahead != 0 && lookahead != '\n') ADVANCE(6);
      END_STATE();
    case 7:
      ACCEPT_TOKEN(sym_number);
      if (lookahead >= '0' && lookahead <= '9') ADVANCE(7);
      END_STATE();
    case 8:
      ACCEPT_TOKEN(sym_identifier);
      if ((lookahead >= 'A' && lookahead <= 'Z') || (lookahead >= 'a' && lookahead <= 'z') || (lookahead >= '0' && lookahead <= '9') || lookahead == '_') ADVANCE(8);
      END_STATE();
    default:
      return false;
  }
}

static const TSLexerMode ts_lex_modes[STATE_COUNT] = {
  {0}, {0}, {0}, {0}, {0}, {0}, {0}, {0}, {0}, {0}, {0}, {0}
};

static const uint16_t ts_parse_table[LARGE_STATE_COUNT][SYMBOL_COUNT] = {
  [0] = {
    [ts_builtin_sym_end] = ACTIONS(1),
    [sym_identifier] = ACTIONS(1),
    [sym_star] = ACTIONS(1),
    [sym_number] = ACTIONS(1),
    [anon_sym_COMMA] = ACTIONS(1),
    [anon_sym_SEMI] = ACTIONS(1),
    [sym_comment] = ACTIONS(1),
  },
  [1] = {
    [ts_builtin_sym_end] = ACTIONS(3),
    [sym_identifier] = ACTIONS(5),
    [sym_star] = ACTIONS(5),
    [sym_number] = ACTIONS(5),
    [anon_sym_COMMA] = ACTIONS(5),
    [sym_comment] = ACTIONS(7),
    [sym_program] = STATE(11),
    [sym_statement] = STATE(2),
    [aux_sym_program_repeat1] = STATE(4),
  },
  [2] = {
    [ts_builtin_sym_end] = ACTIONS(9),
    [sym_identifier] = ACTIONS(9),
    [sym_star] = ACTIONS(9),
    [sym_number] = ACTIONS(9),
    [anon_sym_COMMA] = ACTIONS(9),
    [sym_comment] = ACTIONS(9),
  },
  [3] = {
    [sym_identifier] = ACTIONS(11),
    [sym_star] = ACTIONS(11),
    [sym_number] = ACTIONS(11),
    [anon_sym_COMMA] = ACTIONS(11),
    [anon_sym_SEMI] = ACTIONS(13),
    [aux_sym_statement_repeat1] = STATE(7),
  },
  [4] = {
    [ts_builtin_sym_end] = ACTIONS(15),
    [sym_identifier] = ACTIONS(5),
    [sym_star] = ACTIONS(5),
    [sym_number] = ACTIONS(5),
    [anon_sym_COMMA] = ACTIONS(5),
    [sym_comment] = ACTIONS(17),
    [sym_statement] = STATE(8),
  },
  [5] = {
    [sym_identifier] = ACTIONS(19),
    [sym_star] = ACTIONS(19),
    [sym_number] = ACTIONS(19),
    [anon_sym_COMMA] = ACTIONS(19),
    [anon_sym_SEMI] = ACTIONS(19),
  },
  [6] = {
    [ts_builtin_sym_end] = ACTIONS(21),
    [sym_identifier] = ACTIONS(21),
    [sym_star] = ACTIONS(21),
    [sym_number] = ACTIONS(21),
    [anon_sym_COMMA] = ACTIONS(21),
    [sym_comment] = ACTIONS(21),
  },
  [7] = {
    [sym_identifier] = ACTIONS(23),
    [sym_star] = ACTIONS(23),
    [sym_number] = ACTIONS(23),
    [anon_sym_COMMA] = ACTIONS(23),
    [anon_sym_SEMI] = ACTIONS(25),
  },
  [8] = {
    [ts_builtin_sym_end] = ACTIONS(27),
    [sym_identifier] = ACTIONS(27),
    [sym_star] = ACTIONS(27),
    [sym_number] = ACTIONS(27),
    [anon_sym_COMMA] = ACTIONS(27),
    [sym_comment] = ACTIONS(27),
  },
  [9] = {
    [sym_identifier] = ACTIONS(29),
    [sym_star] = ACTIONS(29),
    [sym_number] = ACTIONS(29),
    [anon_sym_COMMA] = ACTIONS(29),
    [anon_sym_SEMI] = ACTIONS(29),
  },
  [10] = {
    [ts_builtin_sym_end] = ACTIONS(31),
    [sym_identifier] = ACTIONS(31),
    [sym_star] = ACTIONS(31),
    [sym_number] = ACTIONS(31),
    [anon_sym_COMMA] = ACTIONS(31),
    [sym_comment] = ACTIONS(31),
  },
  [11] = {
    [ts_builtin_sym_end] = ACTIONS(33),
  },
};

static const TSParseActionEntry ts_parse_actions[] = {
  [0] = {.entry = {.count = 0, .reusable = false}},
  [1] = {.entry = {.count = 1, .reusable = false}}, RECOVER(),
  [3] = {.entry = {.count = 1, .reusable = true}}, REDUCE(sym_program, 0, 0, 0),
  [5] = {.entry = {.count = 1, .reusable = true}}, SHIFT(3),
  [7] = {.entry = {.count = 1, .reusable = true}}, SHIFT(2),
  [9] = {.entry = {.count = 1, .reusable = true}}, REDUCE(aux_sym_program_repeat1, 1, 0, 0),
  [11] = {.entry = {.count = 1, .reusable = true}}, SHIFT(5),
  [13] = {.entry = {.count = 1, .reusable = true}}, SHIFT(6),
  [15] = {.entry = {.count = 1, .reusable = true}}, REDUCE(sym_program, 1, 0, 0),
  [17] = {.entry = {.count = 1, .reusable = true}}, SHIFT(8),
  [19] = {.entry = {.count = 1, .reusable = true}}, REDUCE(aux_sym_statement_repeat1, 1, 0, 0),
  [21] = {.entry = {.count = 1, .reusable = true}}, REDUCE(sym_statement, 2, 0, 0),
  [23] = {.entry = {.count = 1, .reusable = true}}, SHIFT(9),
  [25] = {.entry = {.count = 1, .reusable = true}}, SHIFT(10),
  [27] = {.entry = {.count = 1, .reusable = true}}, REDUCE(aux_sym_program_repeat1, 2, 0, 0),
  [29] = {.entry = {.count = 1, .reusable = true}}, REDUCE(aux_sym_statement_repeat1, 2, 0, 0),
  [31] = {.entry = {.count = 1, .reusable = true}}, REDUCE(sym_statement, 3, 0, 0),
  [33] = {.entry = {.count = 1, .reusable = true}}, ACCEPT_INPUT(),
};

const TSLanguage *tree_sitter_sql(void) {
  static const TSLanguage language = {
    .abi_version = LANGUAGE_VERSION,
    .symbol_count = SYMBOL_COUNT,
    .alias_count = ALIAS_COUNT,
    .token_count = TOKEN_COUNT,
    .external_token_count = EXTERNAL_TOKEN_COUNT,
    .state_count = STATE_COUNT,
    .large_state_count = LARGE_STATE_COUNT,
    .production_id_count = PRODUCTION_ID_COUNT,
    .field_count = FIELD_COUNT,
    .max_alias_sequence_length = MAX_ALIAS_SEQUENCE_LENGTH,
    .parse_table = &ts_parse_table[0][0],
    .small_parse_table = NULL,
    .small_parse_table_map = NULL,
    .parse_actions = ts_parse_actions,
    .symbol_names = ts_symbol_names,
    .symbol_metadata = ts_symbol_metadata,
    .public_symbol_map = ts_symbol_map,
    .alias_map = ts_non_terminal_alias_map,
    .alias_sequences = &ts_alias_sequences[0][0],
    .lex_modes = ts_lex_modes,
    .lex_fn = ts_lex,
    .primary_state_ids = ts_primary_state_ids,
    .name = "sql_fixture",
  };
  return &language;
}
