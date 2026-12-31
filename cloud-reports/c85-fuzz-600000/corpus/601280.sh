x=ab
for ((i=1;i<=2;i++)); do
  :
  (
    (
      trap 'echo "RETURN:$?:$x"' RETURN
      case "$x$i" in
        a*)
          x+=z
          printf '%s\n' "18:$?:$x"
          (( n % 2 ))
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - RETURN
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
  if [[ $x = b* ]]; then break; fi
done
