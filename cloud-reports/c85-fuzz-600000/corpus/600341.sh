x=b
set -T
trap 'echo "RETURN:$?:$x"' RETURN
if ! false; then
  (
    set -m
    (
      for ((i=1;i<=3;i++)); do
        for j in a b; do
          echo "iter:$?:$i"
          case "$x$1" in
            [ab]*)
              outer() {
                local x=$1
                inner() {
                  local x=$1
                  (( n+=1 ))
                  printf '%s\0' "43:$x:$1:$#"
                  :
                  return "$?"
                }
                ! inner a "$x"
                echo "fn:$?:$x"
              }
              outer "$x" b
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if [[ $x = b* ]]; then break 2; fi
        done
      done
    ) &
    wait %1
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
trap - RETURN
