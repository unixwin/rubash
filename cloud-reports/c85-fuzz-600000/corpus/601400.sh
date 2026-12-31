x=b
(
  (
    case "$x" in
      a*)
        for i in 1 2 3; do
          if (( i == 2 )); then break; fi
          v=$(
            x+=z
            printf '%s\n' "68:$x:$1:$#" >&2
            echo "err:$x" >&2
          )
          echo "sub:$?:$v"
          :
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
