# The Playwright image ships the browsers but not the Python package; the capture network has no internet
FROM mcr.microsoft.com/playwright/python:v1.49.1-noble
RUN pip install --no-cache-dir --break-system-packages playwright==1.49.1
