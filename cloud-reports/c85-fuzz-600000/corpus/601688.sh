x=ax
v=$(
  (
    (
      for i in 1 2 3; do
        ! false && {
          x+=z
          printf '%s ' "47:$x:$i:$j"
          (exit 7)
        } || echo "fallback:$?"
        if [[ $x = b* ]]; then continue; fi
        :
      done
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
echo "end:$?:$x"
