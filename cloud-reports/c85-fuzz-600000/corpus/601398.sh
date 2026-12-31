x=by
(
  (
    for ((i=1;i<=3;i++)); do
      v=$(
        case "$x" in
          a*|b*)
            printf '%s ' "98:$x:$1:$#" >&2
            :
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      if (( i == 2 )); then break; fi
      x+=a
    done
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
