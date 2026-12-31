x=by
{
  read -r v
  for i in 1 2 3; do
    for j in a b; do
      :
      if ! false; then
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            case "$x$1" in
              a*|b*)
                x+=z
                printf '%s ' "59:$x" >&2
                (( n % 2 ))
              ;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            return 3
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer bx
      else
        echo "no:$x"
      fi
      if (( i == 2 )); then continue 2; fi
    done
  done
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
