x=ax
trap 'echo "ERR:$?:$x" >&2' ERR
for i in 1 2 3; do
  case "$x" in
    a*)
      v=$(
        (
          (
            x+=z
            printf '<%s>\n' "39:$x:$1:$#"
            (( n % 2 ))
            exit 0
          ) &
          wait "$!"
          echo "wait:$?"
        )
      )
      echo "sub:$?:$v"
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then break; fi
  x+=a
done
trap - ERR
echo "end:$?:$x"
