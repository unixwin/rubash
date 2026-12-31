x=b
i=0
until (( i >= 3 )); do
  (( ++i ))
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  v=$(
    case "$x$i" in
      a*|b*)
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '%s\n' "34:$x:$v"
            (( n % 2 ))
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
  if (( i == 2 )); then continue; fi
  x+=a
done
