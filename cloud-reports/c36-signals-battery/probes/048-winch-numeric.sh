trap 'echo "size=$size"' 28
for size in 80 132; do kill -28 $$; done
