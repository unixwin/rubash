x=ab
[[ -n $x ]] && {
  case "$x" in
    a|b?)
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          {
            x+=z
            printf '%s\n' "58:$x:$i:$j"
            (exit 2)
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          trap - RETURN
          return 3
        }
        inner b
        echo "fn:$?:$x"
      }
      outer "$x" b
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
