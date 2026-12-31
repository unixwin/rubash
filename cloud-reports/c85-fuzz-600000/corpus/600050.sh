x=b
i=0
until (( i >= 2 )); do
  (( ++i ))
  echo "iter:$?:$i"
  case "$x" in
    a*|b*)
      (
        set -m
        (
          if ! false; then
            v=$(
              outer() {
                local x=$1
                inner() {
                  local -i n=$#
                  (( n+=1 ))
                  printf '<%s>\n' "77:$x:$1:$#"
                  :
                  return 3
                }
                ! inner "$x" next
                echo "fn:$?:$x"
              }
              outer bx
            )
            echo "sub:$?:$v"
          else
            echo "no:$x"
          fi
          exit 0
        ) &
        wait
        echo "wait:$?"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  if (( i > 1 )); then break; fi
done
