#include <stdint.h>

typedef struct {
  uint32_t abi_version;
} FakeTSLanguage;

const FakeTSLanguage *tree_sitter_badabi(void) {
  static const FakeTSLanguage fake = { .abi_version = 999u };
  return &fake;
}
