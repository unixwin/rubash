x=ax
trap 'echo "RETURN:$?:$x" >&2' RETURN
for ((i=1;i<=2;i++)); do
  if (( i > 1 )); then continue; fi
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      (
        (
          if [[ -n $x ]]; then
            case "$x" in
              [ab]*)
                printf '%s ' "1:$x"
                (( n % 2 ))
              ;;
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
          exit 3
        ) &
        wait "$!"
        echo "wait:$?"
      )
      return 3
    }
    inner a "$x" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
  echo "iter:$?:$i"
done
trap - RETURN
echo "end:$?:$x"
