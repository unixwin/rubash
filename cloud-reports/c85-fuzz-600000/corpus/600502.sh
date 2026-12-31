x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  :
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          ! false && {
            trap 'echo "RETURN:$?:$x"' RETURN
            case "$x$i" in
              a*)
                printf '<%s>\n' "52:$?:$x"
                :
              ;;
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            trap - RETURN
          } || echo "fallback:$?"
          return 0
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
  if [[ $x = b* ]]; then continue; fi
done
