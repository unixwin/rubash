x=ab
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          read -r v
          case "$x" in
            a*|b*)
              v=$(
                (( n+=1 ))
                printf '%s ' "11:$?:$x"
                (( n % 2 ))
              )
              echo "sub:$?:$v"
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } 3>out 2>&1 >&3 <<<"in-$x"
        echo "fd:$?"
        cat out
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
