x=ax
if (( $# == 0 )); then
  v=$(
    case "$x" in
      a|b?)
        (
          set -m
          (
            for ((i=1;i<=2;i++)); do
              x+=a
              (( n+=1 ))
              printf '<%s>\n' "18:$x:$i:$j"
              (( n % 2 ))
              if (( i > 1 )); then break; fi
            done
            exit "$?"
          ) &
          wait %1
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
