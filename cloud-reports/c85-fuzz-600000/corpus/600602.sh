x=ab
set -o pipefail
{
  case "$x" in
    [ab]*)
      (( $# == 0 )) && {
        (
          set -m
          (
            outer() {
              local x=$1
              inner() {
                local v=$x
                x+=z
                printf '%s ' "88:$x"
                [[ $x = a* ]]
              }
              inner "$@"
              echo "fn:$?:$x"
            }
            outer bx
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
