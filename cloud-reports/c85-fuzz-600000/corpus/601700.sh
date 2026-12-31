x=a
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    case "$x" in
      a*|b*)
        if ! false; then
          (
            (
              (( n+=1 ))
              printf '<%s>\n' "14:$x:$1:$#"
              false
              exit 3
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        else
          echo "no:$x"
        fi
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - ERR
    if [[ $x = b* ]]; then break 2; fi
    x+=a
  done
done
