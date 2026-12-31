x=by
trap 'echo "EXIT:$?:$x"' EXIT
{
  case "$x" in
    a*)
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          if [[ $x = b* ]]; then break 2; fi
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '%s\0' "52:$?:$x"
              :
            }
            ! inner b
            echo "fn:$?:$x"
          }
          outer "$x" b
          x+=a
        done
      done
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
