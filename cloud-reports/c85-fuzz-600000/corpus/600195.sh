x=by
(
  set -m
  (
    if ! false; then
      case "$x$i" in
        a*|b*)
          i=0
          while (( i < 3 )); do
            (( ++i ))
            if [[ $x = b* ]]; then break; fi
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                (( n+=1 ))
                printf '%s\n' "44:$x" >&2
                false
              }
              ! inner a "$x"
              echo "fn:$?:$x"
            }
            outer bx
            x+=a
          done
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
