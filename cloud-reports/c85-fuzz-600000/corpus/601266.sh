x=a
(
  (
    i=0
    while (( i < 2 )); do
      (( ++i ))
      x+=a
      {
        case "$x$1" in
          a|b?)
            outer() {
              local x=$1
              inner() {
                local x=$1
                x+=z
                printf '<%s>\n' "96:$x:$1:$#"
                echo "err:$x" >&2
                return 0
              }
              ! inner a "$x"
              echo "fn:$?:$x"
            }
            outer "$x" b
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } &>out
      echo "fd:$?"
      cat out
      if (( i > 1 )); then continue; fi
    done
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
