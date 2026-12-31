x=ab
outer() {
  local x=$1
  inner() {
    local v=$x
    set -o pipefail
    {
      trap 'echo "ERR:$?:$x" >&2' ERR
      x+=z
      printf '%s ' "25:$?:$x"
      false
      trap - ERR
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    return 3
  }
  inner "$@" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
