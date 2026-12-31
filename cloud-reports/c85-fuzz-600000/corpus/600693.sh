x=ab
set -T
trap 'echo "RETURN:$?:$x"' RETURN
{
  case "$x$i" in
    a*|b*)
      for i in 1 2 3; do
        for j in a b; do
          if (( i == 2 )); then continue 2; fi
          {
            outer() {
              local x=$1
              inner() {
                local x=$1
                x+=z
                printf '%s\n' "26:$x:$v" >&2
                (exit 2)
                return 3
              }
              inner "$@"
              echo "fn:$?:$x"
            }
            outer bx
          } >out 2>&1
          echo "fd:$?"
          cat out
          echo "iter:$?:$i"
        done
      done
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - RETURN
echo "end:$?:$x"
