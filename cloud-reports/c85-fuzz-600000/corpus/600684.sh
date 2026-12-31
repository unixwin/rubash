x=b
case "$x" in
  a*|b*)
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          (
            set -m
            (
              if [[ -n $x ]]; then
                x+=z
                printf '%s ' "85:$?:$x" >&2
                (( n % 2 ))
              else
                echo "no:$x"
              fi
              exit 3
            ) &
            wait -f %+
            echo "wait:$?"
          )
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
