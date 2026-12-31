trap 'width=101' WINCH
width=72
resize() { local width=40; kill -WINCH $$; echo inside-$width; }
resize
echo outside-$width
