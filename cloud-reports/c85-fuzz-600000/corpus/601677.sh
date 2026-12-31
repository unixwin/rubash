x=ab
for i in 1 2 3; do
  for j in a b; do
    case "$x$1" in
      [ab]*)
        (
          set -m
          (
            outer() {
              local x=$1
              inner() {
                local -i n=$#
                x+=z
                printf '%s\n' "62:$x"
                (( n % 2 ))
                return 0
              }
              ! inner a "$x"
              echo "fn:$?:$x"
            }
            outer ab "$x"
            exit "$?"
          ) &
          wait %1
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    if (( i == 2 )); then break 2; fi
    :
  done
done
