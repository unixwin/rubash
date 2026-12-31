x=b
{
  case "$x" in
    a*|b*)
      if [[ -n $x ]]; then
        trap 'echo "DEBUG:$?:$x"' DEBUG
        outer() {
          local x=$1
          inner() {
            local v=$x
            (
              set -m
              (
                x+=z
                printf '%s ' "33:$x" >&2
                echo "err:$x" >&2
                exit 3
              ) &
              wait %1
              echo "wait:$?"
            )
            return 0
          }
          inner b || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer a b
        trap - DEBUG
      else
        echo "no:$x"
      fi
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} >out 2>&1
echo "fd:$?"
cat out
