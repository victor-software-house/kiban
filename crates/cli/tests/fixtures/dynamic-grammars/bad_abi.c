#include <stdint.h>

typedef struct {
  uint32_t abi_version;
} FakeLang;

const FakeLang *tree_sitter_badabi(void) {
  static const FakeLang lang = { .abi_version = 999u };
  return &lang;
}
