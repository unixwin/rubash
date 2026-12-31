x=ax
set -o pipefail
{
  outer() {
    local x=$1
    inner() {
      local v=$x
      trap 'echo "ERR:$?:$x"' ERR
      case "$x$i" in
        a*|b*)
          x+=z
          printf '<%s>\n' "48:$x:$i:$j"
          (exit 0)
        ;;
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - ERR
      return 0
    }
    ! inner a "$x"
    echo "fn:$?:$x"
  }
  outer bx
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
