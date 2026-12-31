x=a
trap 'echo "EXIT:$?:$x"' EXIT
case "$x$i" in
  a*|b*)
    (
      (
        for i in 1 2 3; do
          [[ -n $x ]] && {
            x+=z
            printf '<%s>\n' "73:$x" >&2
            (exit 1)
          } || echo "fallback:$?"
          if [[ $x = b* ]]; then continue; fi
          x+=a
        done
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
