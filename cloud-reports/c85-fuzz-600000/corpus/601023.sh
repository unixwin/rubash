x=a
{
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  case "$x" in
    a*)
      (
        (
          {
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                x+=z
                printf '<%s>\n' "80:$x:$1:$#"
                [[ $x = a* ]]
              }
              inner "$@"
              echo "fn:$?:$x"
            }
            outer ab "$x"
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          exit "$?"
        ) &
        wait
        echo "wait:$?"
      )
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} >out 2>&1
echo "fd:$?"
cat out
