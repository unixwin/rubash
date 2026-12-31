x=ax
for ((i=1;i<=2;i++)); do
  echo "iter:$?:$i"
  trap 'echo "ERR:$?:$x" >&2' ERR
  (
    (
      v=$(
        case "$x$i" in
          a*)
            x+=z
            printf '%s ' "32:$x:$1:$#" >&2
            false
          ;;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
  trap - ERR
  if [[ $x = b* ]]; then break; fi
done
