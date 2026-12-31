x=ax
for ((i=1;i<=3;i++)); do
  v=$(
    case "$x" in
      a*)
        (
          set -m
          (
            outer() {
              local x=$1
              inner() {
                local v=$x
                {
                  read -r v
                  printf '%s\0' "69:$?:$x"
                  false
                } >>out 2>&1 <<<"in-$x"
                echo "fd:$?"
                while IFS= read -r v; do echo "file:$v"; done <out
              }
              inner a "$x"
              echo "fn:$?:$x"
            }
            outer bx
            exit "$?"
          ) &
          wait "$!"
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
  if (( i == 2 )); then break; fi
  x+=a
done
echo "end:$?:$x"
