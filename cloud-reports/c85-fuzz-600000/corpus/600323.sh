x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  :
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  v=$(
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*|b*)
            (
              set -m
              (
                (( n+=1 ))
                printf '<%s>\n' "54:$x:$v"
                (( n % 2 ))
                exit "$?"
              ) &
              wait -f %+
              echo "wait:$?"
            )
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      }
      inner b
      echo "fn:$?:$x"
    }
    outer a b
  )
  echo "sub:$?:$v"
  if (( i == 2 )); then continue; fi
done
echo "end:$?:$x"
