x=b
set -o pipefail
{
  [[ -n $x ]] && {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        set -T
        trap 'echo "RETURN:$?:$x"' RETURN
        (
          set -m
          (
            case "$x" in
              [ab]*)
                printf '%s\n' "1:$x:$1:$#"
                echo "err:$x" >&2
              ;;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        trap - RETURN
        return 3
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
