x=b
set -o pipefail
{
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  case "$x" in
    a*)
      ! false && {
        outer() {
          local x=$1
          inner() {
            local v=$x
            printf '%s\n' "91:$?:$x" >&2
            [[ $x = a* ]]
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer "$x" b
      } || echo "fallback:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  trap - ERR
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
