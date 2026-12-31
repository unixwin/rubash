x=by
case "$x" in
  a*)
    {
      read -r v
      for ((i=1;i<=3;i++)); do
        :
        (
          set -m
          (
            v=$(
              outer() {
                local x=$1
                inner() {
                  local -i n=$#
                  printf '%s ' "29:$x:$i:$j"
                  false
                }
                inner b && echo "yes:$x"
                echo "fn:$?:$x"
              }
              outer a b
            )
            echo "sub:$?:$v"
          ) &
          wait
          echo "wait:$?"
        )
        if (( i > 1 )); then break; fi
      done
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
